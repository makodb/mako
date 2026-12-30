"""Closed OIDC peer plus a separate, private Community command server.

A synthetic handshake exercises the driver's callback and cache. Only
two fixed test operations can be issued against the command server.
No token, caller-selected address, byte stream or arbitrary command is
forwarded. The server itself supplies application replies and faults.
"""

from contextlib import ExitStack
from select import select
import socket
import struct
import subprocess

from ports import listener as reserve_listener
import bsoncodec
import client_frames
import driver
import loss
from mongo80 import oidc
from mongo80.terms import Binary, Contains, Kind, Long, Violation, check, ok, same_pattern
import wire


def parse_request(raw):
    reader = bsoncodec.Reader(raw)
    length, _, prev, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if length != len(raw) or prev or opcode != wire.OP_MSG or flags or reader.number("B") != 0:
        raise Violation("expected one uncompressed, acknowledged OP_MSG")
    doc = reader.document()
    if reader.pos != reader.end:
        if next(iter(doc)) != "insert" or reader.number("B") != 1 or "documents" in doc:
            raise Violation("unexpected command section")
        size = reader.number("i")
        seq = bsoncodec.Reader(reader.take(size - 4))
        if seq.cstring("identifier") != "documents":
            raise Violation("unexpected sequence name")
        doc["documents"] = [seq.document()]
        if seq.pos != seq.end or reader.pos != reader.end:
            raise Violation("expected a single insert")
    return doc


def credential(doc, number, speculative):
    database = "db" if speculative else "$db"
    if (type(doc) is not dict or doc.get(database) != "$external"
            or not Kind.INTEGER.accepts(doc.get("saslStart")) or doc["saslStart"] != 1
            or doc.get("mechanism") != oidc.LOGIN or type(doc.get("payload")) is not Binary):
        raise Violation("OIDC start shape")
    binary = doc["payload"]
    expected = {"jwt": f"local-protocol-fixture-{number}"}
    if binary.subtype != 0 or not same_pattern(bsoncodec.decode(binary.data), expected):
        raise Violation("expected the public fixture value in the SASL payload")


def command(conn, doc):
    conn.sendall(wire.frame(1, doc))
    return wire.receive(conn, 1)


def activate(controller, doc):
    reply = command(controller, {**doc, "$db": "admin"})
    check(ok(count=Kind.NONNEGATIVE), reply, {})
    return int(reply["count"])


def stored(controller):
    result = command(controller, {**oidc.FIND, "$db": oidc.DB})
    check(ok(cursor=Contains({"id": Long(0), "ns": f"{oidc.DB}.{oidc.COLL}"})), result, {})
    return result["cursor"]["firstBatch"]


class Peer:
    def __init__(self, sockets, port):
        self.sockets = sockets
        self.port = port
        self.listener = sockets.enter_context(reserve_listener())
        self.listener.listen(2)
        self.client = self.application = None
        self.number = self.connections = self.counter = 0
        self.reuse = self.refuse_refresh = self.injected = self.session = False

    def uri(self, *, environment=False):
        address = self.listener.getsockname()[1]
        prop = "&authMechanismProperties=ENVIRONMENT:test" if environment else ""
        return (f"mongodb://127.0.0.1:{address}/?authSource=$external&authMechanism={oidc.LOGIN}"
                f"&appName={oidc.APP}&directConnection=true&retryReads=false&retryWrites=false"
                "&serverSelectionTimeoutMS=3000&connectTimeoutMS=3000&socketTimeoutMS=4000" + prop)

    def accept(self, transcript):
        if self.client or self.connections >= 2:
            raise Violation("unexpected OIDC connection")
        self.connections += 1
        self.client = self.sockets.enter_context(self.listener.accept()[0])
        self.client.settimeout(5)
        first = wire.read_message(self.client)
        hello = client_frames.greeting(first, metadata=True, oidc=True)
        if hello["client"].get("application") != {"name": oidc.APP}:
            raise Violation("wrong application metadata")
        reply = dict(oidc.GREETING)
        if self.session:
            reply["logicalSessionTimeoutMinutes"] = 30
        if "speculative" in hello:
            if self.number != 1:
                raise Violation("speculation before callback")
            credential(hello["speculative"], self.number, True)
            reply["speculativeAuthenticate"] = oidc.SASL
            transcript.append("speculative")
        else:
            transcript.append("hello")
        self.application = self.sockets.enter_context(wire.connect(self.port))
        metadata = {"application": {"name": oidc.APP}, "driver": {"name": "contract", "version": "1"},
                    "os": {"type": "Linux"}}
        check(ok(isWritablePrimary=True), command(self.application, {"hello": 1, "client": metadata, "$db": "admin"}), {})
        self.client.sendall(wire.answer(first, 1, reply, greeting=hello["opcode"] == 2004))

    def check_credential(self, doc):
        credential(doc, self.number, False)

    def handle(self, issue, transcript):
        raw = loss.frame(self.client)
        if raw is None:
            self.client.close()
            self.application.close()
            self.client = self.application = None
            return
        doc = parse_request(raw)
        verb = next(iter(doc))
        transcript.append(verb)
        self.counter += 1
        if verb == "saslStart":
            if not self.reuse:
                self.number += 1
            self.check_credential(doc)
            self.reuse = False
            if self.refuse_refresh and self.number == 2:
                reply = {"ok": 0.0, "code": 18, "codeName": "AuthenticationFailed",
                         "errmsg": "Authentication failed"}
            elif issue and not self.injected and issue["data"]["failCommands"] == ["saslStart"]:
                # Trigger the actual test command without passing credential data.
                challenge = {"saslStart": 1, "mechanism": oidc.LOGIN, "payload": Binary(b""), "$db": "$external"}
                reply = command(self.application, challenge)
                self.injected = True
                self.reuse = reply.get("code") == 20
            else:
                reply = oidc.SASL
        elif verb in ("find", "insert"):
            base = oidc.FIND if verb == "find" else oidc.INSERT
            if verb == "insert" and doc.get("documents") == [oidc.SECOND]:
                base = {"insert": oidc.COLL, "documents": [oidc.SECOND]}
            check(Contains({**base, "$db": oidc.DB}, ("txnNumber", "autocommit", "startTransaction")), doc, {})
            self.application.sendall(wire.frame(self.counter, {**base, "$db": oidc.DB}))
            response = loss.frame(self.application)
            if response is None:
                self.application.close()
                self.client.close()
                self.client = self.application = None
                return
            reply = wire.reply(response, self.counter)
        else:
            raise Violation("unregistered OIDC command")
        self.client.sendall(wire.answer(raw, self.counter + 1, reply))

    def concurrent(self, channel, n):
        # The ten borrowers share an OIDC cache. Service the private peer on
        # one thread, translating each verified find into a fixed empty read.
        server = self.sockets.enter_context(wire.connect(self.port))
        clients, authenticated, used = set(), set(), set()
        finds = 0
        for seq in range(1, 1101):
            ready, _, _ = select([channel, self.listener, *clients], [], [], 12)
            if not ready:
                raise Violation("missing OIDC pool activity")
            if self.listener in ready:
                if len(clients) >= 12:
                    raise Violation("unexpected pool connection count")
                conn = self.sockets.enter_context(self.listener.accept()[0])
                clients.add(conn)
                conn.settimeout(5)
                first = wire.read_message(conn)
                hello = client_frames.greeting(first, metadata=True, oidc=True)
                if hello["client"].get("application") != {"name": oidc.APP}:
                    raise Violation("unexpected pool application")
                reply = dict(oidc.GREETING)
                if "speculative" in hello:
                    credential(hello["speculative"], 1, True)
                    reply["speculativeAuthenticate"] = oidc.SASL
                    authenticated.add(conn)
                conn.sendall(wire.answer(first, seq, reply, greeting=hello["opcode"] == 2004))
            elif channel in ready:
                result = driver.cursor_reply(channel, n)
                result.update(finds=finds, authenticatedConnections=len(used), stored=stored(server))
                return result
            else:
                conn = ready[0]
                raw = loss.frame(conn)
                if raw is None:
                    clients.remove(conn)
                    conn.close()
                    continue
                doc = parse_request(raw)
                name = next(iter(doc))
                if name == "saslStart" and conn not in authenticated:
                    credential(doc, 1, False)
                    authenticated.add(conn)
                    reply = oidc.SASL
                elif name == "find" and conn in authenticated:
                    check(Contains({**oidc.FIND, "$db": oidc.DB}), doc, {})
                    used.add(conn)
                    reply = command(server, {**oidc.FIND, "$db": oidc.DB})
                    finds += 1
                elif name in ("hello", "isMaster", "ismaster"):
                    reply = oidc.GREETING
                else:
                    raise Violation("unexpected OIDC pool command")
                conn.sendall(wire.answer(raw, seq, reply))
        raise Violation("too many OIDC pool requests")

    def call(self, channel, n, issue):
        transcript = []
        self.injected = False
        for _ in range(12):
            watch = [channel, self.listener] + ([self.client] if self.client else [])
            ready, _, _ = select(watch, [], [], 8)
            if not ready:
                raise Violation("missing OIDC protocol turn")
            if self.client in ready:
                self.handle(issue, transcript)
            elif self.listener in ready:
                self.accept(transcript)
            else:
                return driver.cursor_reply(channel, n), transcript
        raise Violation("unexpected OIDC operation count")


def observe(binary, port, plan):
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(plan, p) for p in oidc.histories())):
        raise ValueError("expected a reviewed OIDC program and private port")
    with ExitStack() as sockets:
        peer = Peer(sockets, port)
        peer.session = any("useSession" in s.request for s in plan.steps)
        controller = sockets.enter_context(wire.connect(port))
        check(ok(), command(controller, {"create": oidc.COLL, "$db": oidc.DB}), {})
        channel, client = socket.socketpair()
        sockets.enter_context(channel)
        sockets.enter_context(client)
        channel.settimeout(8)
        results = []
        environment = plan.steps[-1].request.get("oidcEnvironment") == "test"
        with subprocess.Popen([binary, peer.uri(environment=environment)], stdin=client, stdout=client,
                              stderr=subprocess.DEVNULL, env=driver.adapter_env(binary)) as child:
            client.close()
            try:
                for n, (step, packet) in enumerate(zip(plan.steps, driver.inputs(plan), strict=True), 1):
                    issue = step.request.get("oidcControl")
                    if step.request.get("oidcPooledReads"):
                        peer.listener.listen(12)
                        channel.sendall(packet)
                        results.append(peer.concurrent(channel, n))
                        continue
                    peer.refuse_refresh = step.request.get("refuseRefresh", False)
                    if issue:
                        before = activate(controller, issue)
                    try:
                        channel.sendall(packet)
                        observed, transcript = peer.call(channel, n, issue)
                    finally:
                        if issue:
                            after = activate(controller, {"configureFailPoint": "failCommand", "mode": "off"})
                    if "oidcCheck" in step.request:
                        observed.update(oidcWire=transcript, stored=stored(controller))
                        if issue:
                            observed["control"] = {"installed": True, "disabled": True, "activated": after - before}
                    elif transcript:
                        raise Violation("network operation during OIDC callback registration")
                    results.append(observed)
                channel.shutdown(socket.SHUT_WR)
                if peer.session and peer.client:
                    cleanup = loss.frame(peer.client)
                    if cleanup is not None:
                        end = parse_request(cleanup)
                        if next(iter(end)) != "endSessions" or end.get("$db") != "admin":
                            raise Violation("unexpected session cleanup")
                        peer.client.sendall(wire.answer(cleanup, peer.counter + 2, {"ok": 1.0}))
                if child.wait(timeout=8) or channel.recv(1):
                    raise ValueError("OIDC driver failed to terminate cleanly")
            except subprocess.TimeoutExpired as error:
                raise ValueError("OIDC driver did not close") from error
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        return results
