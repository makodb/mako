"""A fixed replica-set link fault within one private three-process deployment."""

from contextlib import ExitStack
import select
import socket
import socketserver
import struct
import threading

from ports import available_port
from bsoncodec import Reader
from mongo80.terms import Violation
import wire


PAIR = {(0, 2), (2, 0)}


def advertised_port(first):
    """The test greeting identifies a peer. Its address is never a routing instruction."""
    reader = Reader(first)
    size, _, previous, opcode, flags = struct.unpack("<iiiiI", reader.take(20))
    if size != len(first) or previous:
        raise Violation("invalid inter-member handshake header")
    if opcode == 2004:
        if reader.cstring("namespace") != "admin.$cmd":
            raise Violation("unexpected inter-member namespace")
        reader.take(8)
        body = reader.document()
        if reader.pos != reader.end:
            raise Violation("unexpected trailing handshake data")
    elif opcode == wire.OP_MSG and flags in (0, 1):
        # A single-body request with responseTo zero has the same frame
        # and optional checksum as a non-streaming OP_MSG reply.
        body = wire.reply(first, 0)
        if next(iter(body), "") == "_isSelf" and "hostInfo" not in body:
            return None
    else:
        raise Violation("expected an initial plain greeting")
    if next(iter(body), "").lower() not in ("ismaster", "hello"):
        raise Violation("unexpected first member request")
    host = body.get("hostInfo")
    if type(host) is not str:
        raise Violation("member greeting missing its test identity")
    name, _, port = host.rpartition(":")
    if not name or not port.isascii() or not port.isdecimal() or not 1 <= len(port) <= 5:
        raise Violation("invalid member identity")
    return int(port)


def shutdown(channel):
    try:
        channel.shutdown(socket.SHUT_RDWR)
    except OSError:
        pass


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        net = self.server.links
        destination = self.server.member
        self.request.settimeout(10)
        try:
            first = self.request.recv(4)
            if not first:
                return
            prefix = first + wire.read_exact(self.request, 4 - len(first))
            size, = struct.unpack("<i", prefix)
            if not 21 <= size <= 1024 * 1024:
                raise Violation("invalid private greeting length")
            first = prefix + wire.read_exact(self.request, size - 4)
            peer = advertised_port(first)
            # Only the two listeners owned by this fixture are reachable.
            # Never select an upstream address from a received message.
            if not net.register(self.request, peer, destination):
                return
            with wire.connect(net.ports[destination]) as upstream:
                upstream.sendall(first)
                while not net.stopping.is_set():
                    ready, _, _ = select.select((self.request, upstream), (), (), 0.5)
                    for channel in ready:
                        data = channel.recv(65536)
                        if not data:
                            return
                        receiver = upstream if channel is self.request else self.request
                        receiver.sendall(data)
        except OSError:
            # Reconnection is intrinsic to a broken link. The assertions
            # on both endpoints independently check availability.
            pass
        except (Violation, ValueError, struct.error) as error:
            net.fail(error)
        finally:
            net.unregister(self.request)


class Listener(socketserver.ThreadingTCPServer):
    allow_reuse_address = False
    request_queue_size = 64

    def __init__(self, links, member):
        self.links, self.member = links, member
        super().__init__(("127.0.0.1", available_port()), Handler)


class Links:
    def __init__(self, ports):
        if (len(ports) != 3 or len(set(ports)) != 3 or
                not all(type(p) is int and 1024 <= p <= 65535 for p in ports)):
            raise ValueError("expected three owned voter ports")
        self.ports = tuple(ports)
        self.stopping = threading.Event()
        self.lock = threading.Lock()
        self.sessions = {}
        self.connected = set()
        self.refused = {edge: 0 for edge in PAIR}
        self.problem = None
        self.cut = False
        self.bootstrap = True
        self.stack = ExitStack()

    def __enter__(self):
        try:
            listeners = [self.stack.enter_context(Listener(self, i)) for i in (0, 2)]
            endpoints = list(self.ports)
            for server in listeners:
                endpoints[server.member] = server.server_address[1]
            if len(set(self.ports + (endpoints[0], endpoints[2]))) != 5:
                raise ValueError("overlapping private ports")
            self.addresses = tuple(f"localhost:{p}" for p in endpoints)
            self.identities = {p: i for ports in (self.ports, endpoints) for i, p in enumerate(ports)}
            for server in listeners:
                worker = threading.Thread(target=server.serve_forever, args=(0.05,))
                worker.start()
                self.stack.callback(worker.join)
                self.stack.callback(server.shutdown)
            return self
        except BaseException:
            self.close()
            raise

    def fail(self, error):
        with self.lock:
            if not self.stopping.is_set() and self.problem is None:
                self.problem = error

    def verify(self):
        if self.problem is not None:
            raise Violation("invalid private replication connection") from self.problem

    def register(self, channel, peer, destination):
        with self.lock:
            if self.stopping.is_set():
                return False
            # Replica configuration checks its own advertised listener
            # before the first hello. Never count this as a peer or leave
            # the unidentified socket open across the fault.
            if peer is None and self.bootstrap and destination in (0, 2):
                self.sessions[channel] = None
                return True
            if peer not in self.identities or destination not in (0, 2):
                raise Violation("unregistered replication endpoint")
            edge = self.identities[peer], destination
            if self.cut and edge in PAIR:
                self.refused[edge] += 1
                return False
            self.sessions[channel] = edge
            self.connected.add(edge)
            return True

    def unregister(self, channel):
        with self.lock:
            self.sessions.pop(channel, None)

    def disconnect(self):
        with self.lock:
            self.verify()
            if self.cut or not PAIR <= self.connected:
                raise Violation("both private links must be established before disconnection")
            self.cut = True
            self.bootstrap = False
            for channel, edge in self.sessions.items():
                if edge is None or edge in PAIR:
                    shutdown(channel)

    def restore(self):
        with self.lock:
            self.verify()
            if not self.cut or not all(self.refused.values()):
                raise Violation("no two-way rejection evidence for the disconnected members")
            self.cut = False
            return self.refused[0, 2], self.refused[2, 0]

    def close(self):
        self.stopping.set()
        with self.lock:
            for channel in self.sessions:
                shutdown(channel)
        self.stack.close()

    def __exit__(self, *args):
        self.close()
