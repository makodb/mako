"""Observe named compression and load balancing histories on an owned loopback deployment.

Replies pass through unchanged. Only the private service identity check
reads the initial hello reply, retaining its serviceId. The retained
metadata excludes physical endpoints. The section observer also
reads synthetic writes and readback commands from its private program.
"""

from contextlib import contextmanager
from pathlib import Path
import socketserver
import struct
import threading

from ports import available_port
from bsoncodec import Reader, encode
import loss
from message_codec import OP_COMPRESSED, OP_MSG, unwrap
from mongo80.terms import Violation
from mongo80.stable import API_KEYS
from mongo80.wire_compression import IDS
import wire


def greeting(msg, *, metadata=False, balance=False, oidc=False, environment=False, updates=False):
    reader = Reader(msg)
    length, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if length != len(msg) or previous != 0:
        raise Violation("invalid C handshake header")
    if opcode == 2004:
        namespace = reader.cstring("command namespace")
        if flags != 4 or reader.number("i") != 0 or reader.number("i") != -1:
            raise Violation("invalid legacy handshake options")
    elif opcode == OP_MSG:
        if flags != 0 or reader.take(1) != b"\0":
            raise Violation("invalid OP_MSG handshake options")
        namespace = None
    else:
        raise Violation("expected plain handshake")
    doc = reader.document()
    if reader.pos != reader.end:
        raise Violation("unexpected handshake section")
    name = next(iter(doc), None)
    if name not in ("isMaster", "ismaster", "hello") or doc[name] != 1:
        raise Violation("expected handshake on new connection")
    extra = {}
    if balance and "loadBalanced" in doc:
        extra["loadBalanced"] = doc["loadBalanced"]
    if oidc and "speculativeAuthenticate" in doc:
        extra["speculative"] = doc["speculativeAuthenticate"]
    if metadata or environment or updates:
        client = doc.get("client")
        if type(client) is not dict:
            raise Violation("missing client metadata")
        # The caller checks this transient projection on a private peer or relay.
        extra["clientBytes"] = len(encode(client))
        if metadata:
            extra["authFields"] = [k for k in ("saslSupportedMechs", "speculativeAuthenticate") if k in doc]
        if updates:
            # Keep the remaining metadata in memory only for an exact
            # BSON comparison within the same isolated process.
            other = {k: v for k, v in client.items() if k != "platform"}
            other["driver"] = {k: v for k, v in client["driver"].items() if k not in ("name", "version")}
            extra["unchanged"] = encode(other)
        if environment:
            extra["environment"] = {"docker": Path("/.dockerenv").is_file()}
            if "env" in client:
                extra["environment"]["env"] = client["env"]
        extra["client"] = {k: client[k] for k in ("driver", "platform", "application") if k in client}
        if type(client.get("os")) is dict:
            extra["client"]["os"] = {"type": client["os"].get("type")}
    return {**extra, "opcode": opcode, "name": name, "namespace": namespace if opcode == 2004 else doc.get("$db"),
            "helloOk": doc.get("helloOk"), "apiVersion": doc.get("apiVersion"),
            "declaration": {key: doc[key] for key in API_KEYS if key in doc},
            "compression": doc.get("compression"), "backpressure": doc.get("backpressure")}


def summary(msg):
    codec = None
    if len(msg) >= 25 and struct.unpack_from("<i", msg, 12)[0] == OP_COMPRESSED:
        codec = msg[24]
        msg = unwrap(msg, IDS)
    name = loss.command(msg)
    if name is None or msg[16] & 2:
        raise Violation("expected acknowledged application command")
    return {"name": name, "codec": codec}


class Connection(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        self.request.settimeout(10)
        try:
            with wire.connect(server.port) as upstream:
                first = True
                while (request := loss.frame(self.request)) is not None:
                    initial = first
                    if first:
                        hello = greeting(request, balance=server.balance, environment=server.environment,
                                         updates=server.updates)
                        with server.lock:
                            server.handshakes.append(hello)
                        first = False
                    else:
                        if server.sections:
                            import message_sections
                            item = message_sections.sections(request)
                        else:
                            item = summary(request)
                        if server.updates and item["name"] == "ping":
                            with server.lock:
                                server.pings.append(hello)
                        names = ("ping",) if server.balance else ("insert", "find", "getMore")
                        keep = item["name"] != "endSessions" if server.sections or server.ping else item["name"] in names
                        if keep:
                            with server.lock:
                                server.requests.append(item)
                    upstream.sendall(request)
                    response = loss.frame(upstream)
                    if response is None:
                        raise Violation("upstream closed before completing the C command")
                    if initial and server.ping:
                        request_id, = struct.unpack_from("<i", request, 4)
                        reply = wire.query_reply(response, request_id)
                        with server.lock:
                            server.greetings.append(reply)
                    if initial and server.service:
                        request_id, = struct.unpack_from("<i", request, 4)
                        reply = wire.reply(response, request_id)
                        if "serviceId" in reply:
                            hello["serviceId"] = reply["serviceId"]
                    self.request.sendall(response)
        except (OSError, ValueError, Violation) as error:
            with server.lock:
                server.errors.append(error)


@contextmanager
def observe(port, *, balance=False, service=False, environment=False, updates=False, sections=False, ping=False):
    if type(port) is not int or not 0 < port < 65536:
        raise ValueError("one private observer port required")
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Connection) as server:
        server.port = port
        server.balance = balance
        server.service = service
        server.environment = environment
        server.updates = updates
        server.sections = sections
        server.ping = ping
        server.greetings = []
        server.pings = []
        server.handshakes = []
        server.requests = []
        server.errors = []
        server.lock = threading.Lock()
        worker = threading.Thread(target=server.serve_forever, args=(0.02,))
        worker.start()
        try:
            yield server
        finally:
            server.shutdown()
            worker.join()
    if server.errors:
        raise ValueError(f"C connection observer failed: {server.errors[0]}")
