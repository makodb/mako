"""Bounded fault injection for one private deployment and C client."""

from contextlib import contextmanager
import socket
import socketserver
import struct
import threading

from ports import available_port
from mongo80.terms import Violation
import wire


def add_concern(message, request_id, error):
    return add_fields(message, request_id, {"writeConcernError": error})


def add_fields(message, request_id, fields):
    """Preserve every original element, including metadata and BSON widths."""
    original = wire.reply(message, request_id)
    if (message[12:21] != struct.pack("<iiB", wire.OP_MSG, 0, 0) or original.get("ok") != 1
            or not fields or set(fields) - {"writeConcernError", "errorLabels"}
            or set(fields).intersection(original) or "writeConcernError" in original or "writeErrors" in original):
        raise Violation("write concern injection requires a plain successful OP_MSG reply")
    extra = wire.encode(fields)[4:-1]
    size = len(message) + len(extra)
    if size > wire.MAX_FRAME:
        raise Violation("oversized write concern reply")
    result = wire.i32(size) + message[4:21] + wire.i32(size - 21) + message[25:-1] + extra + b"\0"
    return result, original


def frame(conn):
    first = conn.recv(4)
    if not first:
        return None
    prefix = first + wire.read_exact(conn, 4 - len(first))
    length, = struct.unpack("<i", prefix)
    if not 16 <= length <= wire.MAX_FRAME:
        raise Violation("invalid frame length at the fault injector")
    return prefix + wire.read_exact(conn, length - 4)


def command(msg):
    opcode, = struct.unpack_from("<i", msg, 12)
    if opcode == 2004:  # legacy hello
        return None
    if opcode != wire.OP_MSG or len(msg) < 28 or msg[20] != 0:
        raise Violation("expected uncompressed OP_MSG body or legacy handshake")
    # First BSON element name follows the size and element type.
    end = msg.find(b"\0", 26)
    if end < 0:
        raise Violation("missing OP_MSG command name")
    return msg[26:end].decode("utf8")


class Attempts:
    """Finite, ordered client command faults. Setup requests are forwarded."""

    def __init__(self, prefix, names, actions, *, overload=False, watch=False, commit=False):
        commands = {"insert", "update", "delete", "findAndModify", "bulkWrite"}
        if commit:
            from mongo80 import transfer_loss
            if (overload or watch or prefix or names != ["commitTransaction"] * 2
                    or tuple(actions) not in transfer_loss.SCRIPTS):
                raise ValueError("only the two commit attempts may be interrupted")
            commands = {"commitTransaction"}
        if watch:
            if (overload or prefix or not 1 <= len(actions) <= 2 or names != ["getMore"] * len(actions)
                    or not all(x == "close" or type(x) is dict and "error" in x for x in actions)):
                raise ValueError("only one or two pre-dispatch getMore faults are allowed")
            commands = {"getMore"}
        if overload:
            commands.update(("aggregate", "find", "count", "distinct", "ping", "getMore", "killCursors",
                             "listDatabases", "listCollections", "listIndexes", "createIndexes", "dropIndexes",
                             "commitTransaction", "abortTransaction"))
            if not all(x == "send" or type(x) is dict and "error" in x for x in actions):
                raise ValueError("only command errors allowed during overload")
        if (not 1 <= len(actions) <= len(names) <= 64 or len(prefix) > 64
                or not set(names) <= commands
                or not all(self.valid(action) for action in actions)):
            raise ValueError("invalid write fault sequence")
        self.prefix = [(key, None) for key in prefix if key in names]
        self.script = list(zip(names, actions))
        self.applied = []
        self.replies = []

    @staticmethod
    def valid(action):
        if type(action) is not dict:
            return action in ("close", "lose", "send")
        if len(action) != 1:
            return False
        (key, reply), = action.items()
        if type(reply) is not dict:
            return False
        if key == "append":
            return ("writeConcernError" in reply and not set(reply) - {"writeConcernError", "errorLabels"}
                    and type(reply["writeConcernError"]) is dict)
        return (key == "error" and reply.get("ok") == 0 and type(reply.get("code")) is int
                and type(reply.get("errmsg")) is str and bool(reply["errmsg"])
                and not set(reply) - {"ok", "code", "errmsg", "errorLabels", "codeName"})

    def next_action(self, name):
        # The lock spans all connections, including the one selected for a retry.
        pending = self.prefix or self.script
        if not pending or name != pending[0][0]:
            return None
        _, action = pending.pop(0)
        if action is not None:
            self.applied.append(action)
        return action


class RouterOutage(Attempts):
    """Two relays share a script. Disable the first route after losing its reply."""

    def __init__(self, ports, actions):
        from mongo80 import transfer_handoff
        if (type(ports) is not tuple or len(ports) != 2 or ports[0] == ports[1]
                or any(type(p) is not int or not 0 < p < 65536 for p in ports)
                or tuple(actions) not in transfer_handoff.SCRIPTS):
            raise ValueError("expected two router ports and an acknowledged first commit")
        super().__init__([], ["commitTransaction"] * 2, actions, commit=True)
        self.ports = ports
        self.lock = threading.Lock()
        self.original = None
        self.offline = False
        self.routes = []

    def route(self, port, name):
        with self.lock:
            if port not in self.ports:
                raise Violation("unexpected transfer endpoint")
            if self.offline and port == self.original:
                # Close even a new connection's initial greeting.
                return "close"
            if name == "update":
                if self.original is None:
                    self.original = port
                if self.original != port or self.routes:
                    raise Violation("transfer write moved or repeated")
            if name != "commitTransaction":
                return None
            if (self.original is None or len(self.routes) >= 3 or
                    not self.routes and port != self.original or self.routes and not self.offline):
                raise Violation("out-of-order transfer commit")
            self.routes.append("original" if port == self.original else "replacement")
            return self.next_action(name)

    def withhold(self, port, response):
        with self.lock:
            if not self.replies:
                if port != self.original or self.routes != ["original"]:
                    raise Violation("missing pinned commit")
                self.offline = True
            elif port == self.original or self.routes != ["original", "replacement"]:
                raise Violation("unexpected retry response")
            self.replies.append(response)


class RouterFault:
    """One pre-dispatch fault on the router chosen for the first insert."""

    def __init__(self, command_name, action):
        if (command_name not in ("commitTransaction", "abortTransaction", "insert", "update", "delete",
                                 "findAndModify", "bulkWrite", "find", "aggregate", "distinct", "ping")
                or not Attempts.valid(action)
                or not (action == "close" or type(action) is dict and "error" in action)):
            raise ValueError("invalid router fault")
        self.name = command_name
        self.action = action
        self.lock = threading.Lock()
        self.first = None
        self.applied = []

    def next_action(self, port, name, request):
        if name not in ("insert", self.name):
            return None
        size, = struct.unpack_from("<i", request, 21)
        if not 5 <= size <= len(request) - 21:
            raise Violation("invalid router command body")
        body = wire.decode(request[21:21 + size])
        if body.get("autocommit") is not False:
            return None
        with self.lock:
            if self.applied:
                return None
            if not body.get("lsid") or "txnNumber" not in body:
                raise Violation("router fault requires a session transaction")
            identity = port, body["lsid"], body["txnNumber"]
            if self.first is None:
                if name != "insert" or body.get("startTransaction") is not True:
                    raise Violation("router fault requires a first insert")
                self.first = identity
                return None
            if name != self.name or self.first != identity or "startTransaction" in body:
                raise Violation("router fault must target the selected router and transaction")
            self.applied.append(self.action)
            return self.action


class Connection(socketserver.BaseRequestHandler):
    def intercept(self, request):
        """Return close, replied, or forward. Supply no data from the endpoint."""
        server = self.server
        with server.lock:
            if server.find_faults:
                if len(server.applied) == len(server.find_faults):
                    return "forward"
                fault = server.find_faults[len(server.applied)]
                server.applied.append(fault)
            else:
                if server.closed_request is not None:
                    return "forward"
                server.closed_request = server.command
                return "close"
        if fault == "close":
            return "close"
        response = wire.frame(93, {"ok": 0, "code": fault, "errmsg": "injected read failure"})
        self.request.sendall(response[:8] + request[4:8] + response[12:])
        return "replied"

    def handle(self):
        server = self.server
        self.request.settimeout(10)
        try:
            with wire.connect(server.port) as upstream:
                while (request := frame(self.request)) is not None:
                    name = command(request)
                    action = None
                    if server.attempts:
                        if type(server.attempts) is RouterFault:
                            action = server.attempts.next_action(server.port, name, request)
                        elif type(server.attempts) is RouterOutage:
                            action = server.attempts.route(server.port, name)
                        else:
                            with server.lock:
                                action = server.attempts.next_action(name)
                        if action and request[16] & 2:
                            raise Violation("faults require acknowledged operations")
                        if action == "close":
                            return
                        if type(action) is dict and "error" in action:
                            response = wire.frame(93, action["error"])
                            self.request.sendall(response[:8] + request[4:8] + response[12:])
                            continue
                    if server.before and name == server.command:
                        result = self.intercept(request)
                        if result == "close":
                            return
                        if result == "replied":
                            continue
                    upstream.sendall(request)
                    if name and request[16] & 2:
                        continue
                    response = frame(upstream)
                    if response is None:
                        raise Violation("upstream closed before a complete reply")
                    if action == "lose":
                        request_id, = struct.unpack_from("<i", request, 4)
                        hidden = wire.reply(response, request_id)
                        if type(server.attempts) is RouterOutage:
                            server.attempts.withhold(server.port, hidden)
                        else:
                            with server.lock:
                                server.attempts.replies.append(hidden)
                        return
                    if type(action) is dict and "append" in action:
                        request_id, = struct.unpack_from("<i", request, 4)
                        response, receipt = add_fields(response, request_id, action["append"])
                        with server.lock:
                            server.attempts.replies.append(receipt)
                    if not server.before and name == server.command:
                        with server.lock:
                            if server.skip:
                                server.skip -= 1
                            elif server.discarded is None:
                                request_id, = struct.unpack_from("<i", request, 4)
                                if server.concern is None:
                                    server.discarded = wire.reply(response, request_id)
                                    # Close before any part of this reply reaches the client.
                                    return
                                response, server.discarded = add_concern(response, request_id, server.concern)
                    self.request.sendall(response)
        except (OSError, ValueError, Violation) as error:
            with server.lock:
                server.errors.append(error)


@contextmanager
def discard_first(port, name, *, before=False, find_faults=(), concern=None, skip=0, attempts=None):
    if attempts is not None and (type(attempts) not in (Attempts, RouterFault, RouterOutage)
                                 or name or before or find_faults or concern or skip):
        raise ValueError("a write attempt script runs in isolation")
    if type(skip) is not int or skip < 0 or (skip and concern is None):
        raise ValueError("only a write concern fault can skip earlier commands")
    if concern is not None and (before or find_faults or type(concern) is not dict):
        raise ValueError("invalid write concern injection")
    if find_faults and (name not in ("find", "aggregate", "listDatabases") or not before or len(find_faults) > 2
                        or any(f != "close" and (type(f) is not int or not 0 < f < 2**31) for f in find_faults)):
        raise ValueError("invalid read fault sequence")
    # No endpoint is taken from a client command or an environment variable.
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Connection) as server:
        server.port = port
        server.attempts = attempts
        server.command = name
        server.before = before
        server.concern = concern
        server.skip = skip
        server.find_faults = tuple(find_faults)
        server.applied = []
        server.closed_request = None
        server.lock = threading.Lock()
        server.errors = []
        server.discarded = None
        worker = threading.Thread(target=server.serve_forever, args=(0.02,))
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()
    if server.errors:
        raise ValueError(f"connection fault injector failed: {server.errors[0]}")
