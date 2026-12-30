"""Adapt the pinned Evergreen fixture to a single private replica endpoint."""

from contextlib import contextmanager
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
import secrets
import shutil
import socket
import threading
from types import SimpleNamespace

from ports import available_port, listener as reserve_listener
import java_observer
from mongo80 import socks_prose as model
from mongo80.terms import same_pattern
import sources

FIXTURE = sources.ORIGINS["socksFixture"]
LOOPBACK = "127.0.0.1"


def prepare(java, offline):
    path = sources.obtain(sources.CACHE / "java-observer" / "socks5srv.py",
                          FIXTURE["url"], FIXTURE["sha256"], offline)
    shutil.copyfile(path, java.parent.parent / "socks5srv.py")
    return FIXTURE["sha256"]


def fixture(java):
    path = java.parent.parent / "socks5srv.py"
    if sources.digest(path.read_bytes()) != FIXTURE["sha256"]:
        raise ValueError("unexpected proxy test fixture")
    # Each listener owns its module. Parallel fixtures cannot replace an
    # entry in sys.modules or change another worker's argv.
    spec = spec_from_file_location("socks5srv", path)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class LocalMember:
    """Accept only the exact test address. Never resolve or connect to peer-supplied names."""

    def __init__(self, port, target):
        self.port = port
        self.target = target
        self.names = []
        self.methods = []
        self.accepted = []
        self.invalid = threading.Event()

    def remap(self, address):
        host, port = address
        if port != self.target or host not in (b"localhost", b"127.0.0.1"):
            self.invalid.set()
            return None, None
        self.names.append(host.decode("ascii"))
        return LOOPBACK, self.port

    def sample(self):
        if self.invalid.is_set():
            raise ValueError("unexpected private proxy destination")
        return {"methods": sorted([list(row) for row in set(self.methods)]), "names": sorted(set(self.names)),
                "attempted": bool(self.methods), "forwarded": bool(self.accepted)}


@contextmanager
def listener(java, member, auth):
    upstream = fixture(java)

    class Handler(upstream.Socks5Handler):
        first = True

        def read_exact(self, n):
            data = super().read_exact(n)
            if self.first and data is not None:
                member.methods.append(tuple(sorted(data)))
                self.first = False
            return data

        def create_outgoing_tcp_connection(self, host, port):
            if (host, port) != (LOOPBACK, member.port):
                member.invalid.set()
                return None
            outgoing = socket.create_connection((LOOPBACK, member.port), timeout=5)
            member.accepted.append(True)
            return outgoing

        def handle(self):
            self.request.settimeout(6)
            try:
                super().handle()
            except (BrokenPipeError, ConnectionResetError):
                return

    args = SimpleNamespace(auth=auth, map=[])
    with upstream.Socks5Server((LOOPBACK, available_port()), Handler, args) as server:
        server.address_remapper = member
        worker = threading.Thread(target=server.serve_forever, args=(0.02,))
        worker.start()
        try:
            yield server.server_address[1]
        finally:
            server.shutdown()
            worker.join()


def observe(port, req, java, ca):
    if (type(port) is not int or not 0 < port < 65536 or not isinstance(java, Path)
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())
            or (ca is not None) != req["tls"]):
        raise ValueError("unregistered SOCKS client projection")
    # Only the equivalence class of the disposable credential enters the model.
    user, value = secrets.token_hex(9), secrets.token_hex(15)
    auth = user + ":" + value if req["protected"] else None
    with reserve_listener() as reserved:
        target = reserved.getsockname()[1] if req["direct"] else port
        member = LocalMember(port, target)
        client = {"direct": req["direct"], "form": req["form"], "target": target}
        if req["credential"] != "absent":
            if req["credential"] == "unrecognized":
                user, value = "other", secrets.token_hex(15)
            client.update(user=user, value=value)
        if ca is not None:
            client.update(ca=str(ca.resolve()))
        with listener(java, member, auth) as proxy:
            result = java_observer.execute(java, proxy, client, {}, socks=True)
        return {**member.sample(), **result}
