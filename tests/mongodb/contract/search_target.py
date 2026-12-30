"""A temporary, loopback-only scripted search peer for real MongoDB commands."""

from collections import deque
from contextlib import contextmanager
import socketserver
import struct
import threading

from ports import available_port
import bsoncodec
import loss
import wire
from mongo80 import operator_trials, search_service
from mongo80.client import Call
from mongo80.terms import Step, Violation, check

HELLO = {"ok": 1.0, "ismaster": True, "isWritablePrimary": True, "helloOk": True,
         "minWireVersion": 0, "maxWireVersion": 25, "maxBsonObjectSize": 16777216,
         "maxMessageSizeBytes": 48000000, "maxWriteBatchSize": 100000}
HANDSHAKE = ("isMaster", "ismaster", "hello")


def body(msg):
    """Only legacy hello and uncompressed OP_MSG with one body are needed."""
    if loss.command(msg) is not None:
        return wire.reply(msg, 0), False
    reader = bsoncodec.Reader(msg)
    size, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if (size != len(msg) or previous or opcode != 2004 or flags not in (0, 4)
            or reader.cstring("namespace") != "admin.$cmd"
            or reader.number("i") or reader.number("i") not in (1, -1)):
        raise Violation("invalid search peer OP_QUERY")
    doc = reader.document()
    if next(iter(doc), None) not in HANDSHAKE or reader.pos != reader.end:
        raise Violation("only a greeting may use search peer OP_QUERY")
    return doc, True


class Script:
    def __init__(self):
        self.lock = threading.Lock()
        self.pending = None
        self.failure = None

    def exchange(self, step, env):
        if type(step) is not search_service.Exchange:
            raise Violation("unregistered search request")
        return self._conversation(step.peer, env)

    def constraint(self, step, env):
        if type(step) is operator_trials.SearchCall:
            return self._conversation(step.peer, env)
        if type(step) not in (Step, Call, operator_trials.Rejection, operator_trials.RejectedCall):
            raise Violation("unregistered search constraint")
        # The seed, catalog lookup, rejection and final read must be local.
        return self._conversation((), env)

    @contextmanager
    def _conversation(self, script, env):
        with self.lock:
            if self.failure:
                raise self.failure
            if self.pending is not None:
                raise Violation("overlapping search request")
            self.pending = deque(script)
            self.bindings = dict(env)
        try:
            yield
        finally:
            with self.lock:
                remaining = len(self.pending)
                self.pending = self.bindings = None
                if self.failure:
                    raise self.failure
        if remaining:
            raise Violation(f"missing {remaining} search service request(s)")

    def respond(self, doc):
        if next(iter(doc), None) in HANDSHAKE:
            return HELLO
        with self.lock:
            if not self.pending:
                raise Violation("unexpected search request " + str(next(iter(doc), None)))
            expected, result = self.pending.popleft()
            if next(iter(doc), None) != next(iter(expected.fields)):
                raise Violation("incorrect search command " + str(next(iter(doc), None)))
            try:
                check(expected, doc, self.bindings, "search request")
            except Violation as error:
                user = doc.get("userCommand")
                if type(user) is dict:
                    raise Violation(f"{error} (userCommand keys {list(user)})") from error
                raise
            return result

    def record(self, error):
        with self.lock:
            self.failure = self.failure or Violation(str(error))


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        conn = self.request
        script = self.server.script
        conn.settimeout(60)
        try:
            while (msg := loss.frame(conn)) is not None:
                doc, legacy = body(msg)
                try:
                    result = script.respond(doc)
                except Violation as error:
                    script.record(error)
                    result = {"ok": 0.0, "code": 2, "errmsg": "unplanned search request"}
                conn.sendall(wire.answer(msg, 1, result, greeting=legacy))
        except (OSError, ValueError, Violation, struct.error) as error:
            script.record(error)


@contextmanager
def listen():
    script = Script()
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Handler) as server:
        server.daemon_threads = True
        server.script = script
        script.port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield script
        finally:
            server.shutdown()
            thread.join()
