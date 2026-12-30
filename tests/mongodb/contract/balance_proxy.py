"""Loopback TCP distributor for the owned mongos PROXY listeners."""

from contextlib import contextmanager
import select
import socket
import socketserver
import threading

from ports import available_port


HOST = "127.0.0.1"


def header(source, destination):
    # Forward the endpoint addresses of the actual accepted loopback
    # connection. Neither address nor port comes from a test request.
    if any(ip != HOST or type(port) is not int or not 0 < port < 65536 for ip, port in (source, destination)):
        raise ValueError("expected owned IPv4 loopback endpoints")
    return f"PROXY TCP4 {HOST} {HOST} {source[1]} {destination[1]}\r\n".encode("ascii")


class Proxy(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        with server.lock:
            port = server.members[server.total % len(server.members)]
            server.total += 1
        try:
            with socket.create_connection((HOST, port), timeout=5) as upstream:
                if not server.passthrough:
                    upstream.sendall(header(self.client_address, self.request.getsockname()))
                upstream.settimeout(10)
                self.request.settimeout(10)
                pair = {self.request: upstream, upstream: self.request}
                while not server.closed.is_set():
                    for source in select.select(list(pair), [], [], 0.1)[0]:
                        data = source.recv(65536)
                        if not data:
                            return
                        pair[source].sendall(data)
        except (ConnectionResetError, BrokenPipeError):
            # Some cases intentionally close the connection during a command.
            return
        except (OSError, ValueError) as exc:
            with server.lock:
                server.errors.append(type(exc).__name__)


@contextmanager
def listener(members, *, dns_fixture=False, passthrough=False):
    if (type(members) is not tuple or len(members) not in (1, 2) or len(set(members)) != len(members)
            or any(type(port) is not int or not 0 < port < 65536 for port in members)):
        raise ValueError("one or two distinct private listener ports required")
    if dns_fixture and members != (27050, 27051):
        raise ValueError("expected the two DNS fixture listeners")
    if type(passthrough) is not bool or passthrough and (dns_fixture or len(members) != 1):
        raise ValueError("TLS relay requires one private listener")
    with socketserver.ThreadingTCPServer((HOST, 8000 if dns_fixture else available_port()), Proxy) as server:
        server.passthrough = passthrough
        server.members = members
        server.lock = threading.Lock()
        server.closed = threading.Event()
        server.errors = []
        server.total = 0
        worker = threading.Thread(target=server.serve_forever, args=(0.02,))
        worker.start()
        try:
            yield server.server_address[1]
        finally:
            server.closed.set()
            server.shutdown()
            worker.join()
    if server.errors:
        raise RuntimeError("private load balancer failed " + ", ".join(server.errors))
