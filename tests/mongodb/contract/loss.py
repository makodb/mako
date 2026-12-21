"""Bounded fault injection for a single owned loopback server and C client."""

from contextlib import contextmanager
import socket
import socketserver
import struct
import threading

from mongo80.terms import Violation
import wire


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
                    if not server.before and name == server.command:
                        with server.lock:
                            if server.discarded is None:
                                request_id, = struct.unpack_from("<i", request, 4)
                                server.discarded = wire.reply(response, request_id)
                                # Close before any part of this reply reaches the client.
                                return
                    self.request.sendall(response)
        except (OSError, ValueError, Violation) as error:
            with server.lock:
                server.errors.append(error)


@contextmanager
def discard_first(port, name, *, before=False, find_faults=()):
    if find_faults and (name != "find" or not before or len(find_faults) > 2
                        or any(f != "close" and (type(f) is not int or not 0 < f < 2**31) for f in find_faults)):
        raise ValueError("invalid find fault sequence")
    # No endpoint is taken from a client command or an environment variable.
    with socketserver.ThreadingTCPServer(("127.0.0.1", 0), Connection) as server:
        server.port = port
        server.command = name
        server.before = before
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
