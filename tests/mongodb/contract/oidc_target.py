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
        self.listener = sockets.enter_context(socket.socket())
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(2)
        self.client = self.application = None
        self.number = self.connections = self.counter = 0

    def uri(self):
        address = self.listener.getsockname()[1]
        return (f"mongodb://127.0.0.1:{address}/?authSource=$external&authMechanism={oidc.LOGIN}"
                f"&appName={oidc.APP}&directConnection=true&retryReads=false&retryWrites=false"
                "&serverSelectionTimeoutMS=3000&connectTimeoutMS=3000&socketTimeoutMS=4000")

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
            self.number += 1
            credential(doc, self.number, False)
            if issue and issue["data"]["failCommands"] == ["saslStart"]:
                # Trigger the actual test command without passing credential data.
                challenge = {"saslStart": 1, "mechanism": oidc.LOGIN, "payload": Binary(b""), "$db": "$external"}
                reply = command(self.application, challenge)
            else:
                reply = oidc.SASL
        elif verb in ("find", "insert"):
            base = oidc.FIND if verb == "find" else oidc.INSERT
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

    def call(self, channel, n, issue):
        transcript = []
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
        controller = sockets.enter_context(wire.connect(port))
        check(ok(), command(controller, {"create": oidc.COLL, "$db": oidc.DB}), {})
        channel, client = socket.socketpair()
        sockets.enter_context(channel)
        sockets.enter_context(client)
        channel.settimeout(8)
        results = []
        with subprocess.Popen([binary, peer.uri()], stdin=client, stdout=client,
                              stderr=subprocess.DEVNULL, env=driver.adapter_env(binary)) as child:
            client.close()
            try:
                for n, (step, packet) in enumerate(zip(plan.steps, driver.inputs(plan), strict=True), 1):
                    issue = step.request.get("oidcControl")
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
                if child.wait(timeout=8) or channel.recv(1):
                    raise ValueError("OIDC driver failed to terminate cleanly")
            except subprocess.TimeoutExpired as error:
                raise ValueError("OIDC driver did not close") from error
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait()
        return results
