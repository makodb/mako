"""A closed human OIDC fixture. Community receives fixed reads and fault controls only."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
from select import select
import socket
import struct
import warnings

from ports import listener as reserve_listener
import bsoncodec
import loss
from mongo80 import oidc, oidc_human as model
from mongo80.terms import Binary, Contains, Violation, check, ok, same_pattern
import oidc_target as base
import wire


ISSUER = "https://identity.example.invalid"
LABEL = "local-protocol-fixture-"
REFRESH = "local-refresh-fixture"
REJECTED = {"ok": 0.0, "code": 18, "codeName": "AuthenticationFailed", "errmsg": "Authentication failed"}


class CreatedClient(Violation):
    """The forbidden URI constructed a client, with no observed application activity."""


class UnconfirmedSetting(Violation):
    """Configuration failed without identifying the prohibited property."""


def construction_difference(plan, actual):
    """Only identify isolated constructor outcomes. Never include a user-supplied value."""
    for case in ("1.7", "1.7b", "1.7srv"):
        if not same_pattern(plan, model.history(case)):
            continue
        expected = plan.steps[0].expect
        alternatives = {"result": "created"} if case == "1.7srv" else {"results": ["created"]}
        if same_pattern(actual, {**expected, **alternatives}):
            raise CreatedClient() from None
        if case == "1.7" and same_pattern(actual, {**expected, "results": ["unconfirmed"]}):
            raise UnconfirmedSetting() from None
        break


def request(raw):
    if struct.unpack_from("<i", raw, 12)[0] == wire.OP_MSG:
        return base.parse_request(raw), False
    reader = bsoncodec.Reader(raw)
    size, _, prev, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if (size != len(raw) or prev or opcode != 2004 or flags not in (0, 4)
            or reader.cstring("namespace") != "admin.$cmd" or reader.number("i") != 0
            or reader.number("i") != -1):
        raise Violation("expected loopback greeting")
    doc = reader.document()
    if reader.pos != reader.end or next(iter(doc)) not in ("isMaster", "ismaster", "hello"):
        raise Violation("unexpected legacy message")
    return doc, True


def callbacks(req, sample):
    from pymongo.auth_oidc import OIDCCallback, OIDCCallbackResult
    from pymongo.monitoring import CommandListener

    cached = REFRESH + ("-unusable" if req["case"] in ("4.3", "4.4") else "")

    class Handler(OIDCCallback):
        def fetch(self, context):
            info = context.idp_info
            valid = (context.version == 1 and context.timeout_seconds == 300
                     and context.username == req["username"] and info is not None
                     and info.issuer == ISSUER and info.requestScopes == ["fixture"]
                     and info.clientId == ("local-test" if req["clientId"] else None))
            token = context.refresh_token
            sample["callbacks"].append(valid and token in (None, cached))
            sample["refresh"].append(token == cached)
            if req["case"] == "2.2":
                return None
            refresh = None if req["case"] == "4.2" else cached
            return OIDCCallbackResult(LABEL + str(len(sample["callbacks"])), refresh_token=refresh)

    class Listener(CommandListener):
        def record(self, event, name):
            if event.command_name == "find":
                sample["events"].append(name)

        def started(self, event):
            self.record(event, "started")

        def succeeded(self, event):
            self.record(event, "succeeded")

        def failed(self, event):
            self.record(event, "failed")

    return Handler(), Listener()


class Peer:
    def __init__(self, stack, port, req, sample):
        self.stack, self.req, self.sample = stack, req, sample
        self.listener = stack.enter_context(reserve_listener())
        self.listener.listen(4)
        self.controller = stack.enter_context(wire.connect(port))
        self.server = stack.enter_context(wire.connect(port))
        self.connections = set()
        self.ready = set()
        self.conversation = set()
        self.number = 0
        self.auth_fault = False
        self.port = port
        self.greet()
        check(ok(), base.command(self.controller, {"create": oidc.COLL, "$db": oidc.DB}), {})

    def greet(self):
        app = {"application": {"name": oidc.APP}, "driver": {"name": "contract", "version": "1"},
               "os": {"type": "Linux"}}
        check(ok(), base.command(self.server, {"hello": 1, "client": app, "$db": "admin"}), {})

    def result(self, conn, doc):
        verb = next(iter(doc))
        transcript = self.sample["wire"]
        if verb in ("isMaster", "ismaster", "hello"):
            reply = dict(oidc.GREETING)
            if "speculativeAuthenticate" in doc:
                if not self.number:
                    raise Violation("unexpected initial speculation")
                base.credential(doc["speculativeAuthenticate"], self.number, True)
                transcript.append("speculative")
                reply["speculativeAuthenticate"] = oidc.SASL
                self.ready.add(conn)
            return reply
        if verb == "find" and conn in self.ready:
            check(Contains({**oidc.FIND, "$db": oidc.DB}), doc, {})
            transcript.append("find")
            self.server.sendall(wire.frame(2, {**oidc.FIND, "$db": oidc.DB}))
            raw = loss.frame(self.server)
            if raw is None:
                self.server.close()
                self.server = self.stack.enter_context(wire.connect(self.port))
                self.greet()
                self.ready.discard(conn)
                return None
            answer = wire.reply(raw, 2)
            if answer.get("code") == 391:
                self.ready.discard(conn)
            return answer
        if (verb not in ("saslStart", "saslContinue") or doc.get("$db") != "$external"
                or type(doc.get("payload")) is not Binary or doc["payload"].subtype != 0):
            raise Violation("unexpected human OIDC command")
        data = bsoncodec.decode(doc["payload"].data)
        if verb == "saslStart":
            if doc.get("mechanism") != oidc.LOGIN:
                raise Violation("unknown mechanism")
            if "jwt" not in data:
                wanted = {"n": self.req["username"]} if self.req["username"] else {}
                if not same_pattern(data, wanted):
                    raise Violation("unexpected principal")
                transcript.append("principal")
                if self.auth_fault:
                    challenge = {"saslStart": 1, "mechanism": oidc.LOGIN, "payload": Binary(b""), "$db": "$external"}
                    return base.command(self.server, challenge)
                if self.req["multiple"] and not wanted:
                    return REJECTED
                info = {"issuer": ISSUER, "requestScopes": ["fixture"]}
                if self.req["clientId"]:
                    info["clientId"] = "local-test"
                self.conversation.add(conn)
                return {"ok": 1.0, "conversationId": 1, "done": False, "payload": Binary(bsoncodec.encode(info))}
            transcript.append("token")
        else:
            if conn not in self.conversation or doc.get("conversationId") != 1:
                raise Violation("missing principal step")
            self.conversation.remove(conn)
            transcript.append("continue")
        self.number += 1
        if not same_pattern(data, {"jwt": LABEL + str(self.number)}):
            raise Violation("expected a fixed local callback label")
        if self.req["case"] == "4.4" and self.number >= 2:
            return REJECTED
        self.ready.add(conn)
        return oidc.SASL

    def service(self, future, notify):
        for sequence in range(1, 56):
            readable, _, _ = select([notify, self.listener, *self.connections], [], [], 8)
            if notify in readable:
                notify.recv(1)
                return future.result()
            if self.listener in readable:
                if len(self.connections) >= 6:
                    raise Violation("too many local connections")
                conn = self.stack.enter_context(self.listener.accept()[0])
                conn.settimeout(4)
                self.connections.add(conn)
            elif readable:
                conn = readable[0]
                raw = loss.frame(conn)
                if raw:
                    doc, legacy = request(raw)
                    reply = self.result(conn, doc)
                    if reply is not None:
                        conn.sendall(wire.answer(raw, sequence, reply, greeting=legacy))
                        continue
                self.connections.remove(conn)
                self.ready.discard(conn)
                self.conversation.discard(conn)
                conn.close()
            else:
                raise Violation("missing human OIDC request")
        raise Violation("too many local requests")


def application(peer):
    from pymongo import MongoClient
    req = peer.req
    handler, listener = callbacks(req, peer.sample)
    uri = "mongodb://127.0.0.1:" + str(peer.listener.getsockname()[1]) + "/"
    properties = {"OIDC_HUMAN_CALLBACK": handler, "ALLOWED_HOSTS": req["allowed"]}
    if req["case"] == "1.6b":
        uri += "?ignored=example.invalid"
    args = {"username": req["username"]} if req["username"] else {}
    if req["case"] in ("1.7", "1.7b"):
        # Keep URI-only validation separate from the programmatic callback.
        uri += "?authMechanismProperties=ALLOWED_HOSTS:%5B%22example.invalid%22%5D"
        if req["case"] == "1.7b":
            args["authMechanismProperties"] = {"OIDC_HUMAN_CALLBACK": handler}
    else:
        args["authMechanismProperties"] = properties
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", UserWarning)
        return MongoClient(uri, appname=oidc.APP, authSource="$external", authMechanism=oidc.LOGIN,
                           event_listeners=[listener], connect=False,
                           retryReads=False, retryWrites=False, directConnection=True,
                           serverSelectionTimeoutMS=3000, connectTimeoutMS=3000, socketTimeoutMS=4000, **args)


def read(client):
    from pymongo.errors import AutoReconnect, ConfigurationError, OperationFailure
    try:
        return "ok" if not list(client[oidc.DB][oidc.COLL].find({})) else "unexpected"
    except ConfigurationError:
        return "config"
    except AutoReconnect:
        return "network"
    except OperationFailure as e:
        return "auth" if e.code == 18 else "other"
    except (TypeError, ValueError):
        return "invalid"


def observe(port, req):
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered human OIDC projection")
    if req["case"] in model.CONSTRUCTORS:
        import handshake_target
        record = json.loads(handshake_target._isolated(port, {}, json.dumps(req).encode("utf-8")))
        if (type(record) is not dict or set(record) != {"result", "callbacks"}
                or record["result"] not in ("config", "created") or type(record["callbacks"]) is not int
                or record["callbacks"] < 0):
            raise ValueError("invalid construction report")
        return record
    from pymongo.errors import ConfigurationError
    sample = {key: [] for key in ("wire", "results", "events", "callbacks", "refresh", "counts")}
    with ExitStack() as stack:
        peer = Peer(stack, port, req, sample)
        try:
            client = application(peer)
        except ConfigurationError as error:
            if req["case"] == "1.7" and "allowed_hosts" not in str(error).lower():
                sample["results"].append("unconfirmed")
            else:
                sample["results"].append("config")
        else:
            stack.callback(client.close)
            if req["case"] in ("1.7", "1.7b"):
                # The predicate is construction failure. End the observation before opening a socket.
                sample["results"].append("created")
                sample["stored"] = base.stored(peer.controller)
                return sample
            sender, notify = socket.socketpair()
            stack.enter_context(sender)
            stack.enter_context(notify)
            executor = stack.enter_context(ThreadPoolExecutor(max_workers=1))
            for issue in req["controls"] or [None]:
                peer.auth_fault = issue is not None and issue["data"]["failCommands"] == ["saslStart"]
                if issue:
                    before = base.activate(peer.controller, issue)
                try:
                    future = executor.submit(read, client)
                    future.add_done_callback(lambda _: sender.sendall(b"1"))
                    sample["results"].append(peer.service(future, notify))
                finally:
                    if issue:
                        after = base.activate(peer.controller, {"configureFailPoint": "failCommand", "mode": "off"})
                        sample["counts"].append(after - before)
        sample["stored"] = base.stored(peer.controller)
    return sample
