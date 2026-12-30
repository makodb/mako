"""Change only the timeout in a private replica member's hello replies.

The client must independently inspect an application hello. All other
requests and replies, including the read and write results, pass unchanged.
"""

import socketserver
import struct
import threading

from ports import available_port
import driver
import loss
from message_codec import OP_MSG
from mongo80 import session_support as model
from mongo80.terms import Violation
from session_heartbeat_target import body
import wire


def transform(frame, request_id, mode):
    if mode not in model.MODES or len(frame) < 26:
        raise Violation("invalid session capability observation")
    size, _, response, opcode, flags = struct.unpack_from("<iiiiI", frame)
    if size != len(frame) or response != request_id:
        raise Violation("invalid hello response header")
    if opcode == OP_MSG and not flags:
        document = wire.reply(frame, request_id)
        offset = 21
    elif opcode == 1:
        document = wire.query_reply(frame, request_id)
        offset = 36
    else:
        raise Violation("expected a single hello document")
    if document.get("ok") != 1 or document.get("maxWireVersion") != 25 or document.get(model.TIMEOUT) != 30:
        raise Violation("expected a session-capable MongoDB 8.0 hello")
    if mode == "present":
        return frame
    # Preserve exact BSON types, ordering and all other fields.
    field = wire.encode({model.TIMEOUT: 30})[4:-1]
    replacement = wire.encode({model.TIMEOUT: None})[4:-1] if mode == "null" else b""
    payload = frame[offset + 4:]
    if payload.count(field) != 1:
        raise Violation("ambiguous timeout field")
    changed = payload.replace(field, replacement, 1)
    doc = wire.i32(len(changed) + 4) + changed
    if mode == "null":
        document[model.TIMEOUT] = None
    else:
        del document[model.TIMEOUT]
    if wire.decode(doc) != document:
        raise Violation("unexpected change to hello document")
    return wire.i32(offset + len(doc)) + frame[4:offset] + doc


class Connection(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(10)
        server = self.server
        try:
            with wire.connect(server.port) as upstream:
                first = True
                while (request := loss.frame(self.request)) is not None:
                    name = loss.command(request)
                    hello = name in (None, "hello", "isMaster", "ismaster")
                    if hello:
                        number, _, command = body(request)
                        if next(iter(command), None) not in ("hello", "isMaster", "ismaster"):
                            raise Violation("unexpected session handshake")
                    elif first or name not in ("find", "insert", "endSessions"):
                        raise Violation("unexpected request on controlled session client")
                    upstream.sendall(request)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("no private session reply")
                    if hello:
                        response = transform(response, number, server.mode)
                        if first:
                            server.handshakes += 1
                        elif name == "hello":
                            server.probes += 1
                    self.request.sendall(response)
                    first = False
        except (OSError, ValueError, Violation) as error:
            server.errors.append(error)


def observe(binary, port, plan):
    if type(port) is not int or not 0 < port < 65536:
        raise ValueError("one private replica port required")
    mode = model.condition(plan)
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Connection) as server:
        server.mode, server.port = mode, port
        server.handshakes = server.probes = 0
        server.errors = []
        thread = threading.Thread(target=server.serve_forever, args=(0.02,))
        thread.start()
        try:
            results = driver.invoke(binary, server.server_address[1], plan)
        finally:
            server.shutdown()
            thread.join()
    if server.errors:
        raise ValueError(f"session capability observer failed {server.errors[0]}")
    if server.handshakes < 1 or server.probes != 1:
        raise Violation("missing session capability handshake or hello probe")
    return results
