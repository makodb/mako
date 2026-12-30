"""Fixed loopback KMS transport. Collect handshakes, never serve a key request."""

from pathlib import Path
import socketserver
import ssl
import subprocess
import tempfile
import threading
from types import SimpleNamespace

from ports import available_port
from mongo80 import key_vault, kmip_transport as model
from mongo80.terms import Violation, same_pattern
import bsoncodec
import deadline_samples
import driver
import transport
import vault_build
import wire
import oidc_target


HOST = "kmip.example.test"
CONNECT = (b"CONNECT kmip.example.test:5696 HTTP/1.1\r\n"
           b"Host: kmip.example.test:5696\r\n\r\n")
ACCEPTED = b"HTTP/1.1 200 Connection Established\r\n\r\n"


def context(root, req, state, *, proxy):
    folder = root / ("proxy" if proxy else "service")
    ca, pem = transport.issue(folder, client=not proxy, kmip=not proxy and req["fixture"] != "wrong-name")
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(pem)
    if not proxy:
        tls.load_verify_locations(cafile=ca)
        tls.verify_mode = ssl.CERT_REQUIRED

    def record(sock, name, ctx):
        state["proxyNames" if proxy else "names"].append(
            name if name in (HOST, "localhost") else "other")

    tls.sni_callback = record
    return tls


def probe(stream, tls, state):
    """Independently negotiate KMS TLS inside the callback stream."""
    incoming, outgoing = ssl.MemoryBIO(), ssl.MemoryBIO()
    session = tls.wrap_bio(incoming, outgoing, server_side=True)
    handshake = False
    for _ in range(32):
        try:
            if not handshake:
                session.do_handshake()
                handshake = True
                if not session.getpeercert():
                    raise Violation("missing client certificate")
                state["clients"] += 1
            # Check for the start of application traffic. No message is
            # parsed or retained and no KMIP response is sent.
            if session.read(1):
                state["requests"] += 1
            return
        except ssl.SSLWantReadError:
            if outgoing.pending:
                stream.sendall(outgoing.read())
            data = stream.recv(16384)
            if not data:
                return
            incoming.write(data)
        except ssl.SSLError:
            if outgoing.pending:
                stream.sendall(outgoing.read())
            return
    raise Violation("KMS TLS handshake did not complete")


class Handler(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.settimeout(5)
        server = self.server
        state = server.state
        state["accepted"] += 1
        if state["accepted"] > 8:
            raise Violation("too many KMS callback connections")
        if server.route == "https":
            with server.proxy.wrap_socket(self.request, server_side=True) as stream:
                self.transport(stream)
        else:
            self.transport(self.request)

    def transport(self, stream):
        server = self.server
        if server.route != "local":
            if wire.read_exact(stream, len(CONNECT)) != CONNECT:
                raise Violation("unexpected KMS CONNECT target")
            server.state["tunnels"] += 1
            stream.sendall(ACCEPTED)
        probe(stream, server.service, server.state)


class Peer(socketserver.TCPServer):
    def handle_error(self, request, client_address):
        self.failed = True


def run(binary, port, req):
    state = {"accepted": 0, "names": [], "proxyNames": [], "clients": 0, "requests": 0, "tunnels": 0}
    with tempfile.TemporaryDirectory() as tmp, Peer(("127.0.0.1", available_port()), Handler) as server:
        root = Path(tmp)
        server.state, server.route, server.failed = state, req["route"], False
        server.service = context(root, req, state, proxy=False)
        if server.route == "https":
            server.proxy = context(root, req, state, proxy=True)
        if req["fixture"] == "wrong-ca":
            transport.issue(root / "other")
        arg = bsoncodec.encode({**req, "servicePort": server.server_address[1]})
        observer = threading.Thread(target=server.serve_forever, args=(0.03,), daemon=True)
        observer.start()
        try:
            uri = f"mongodb://127.0.0.1:{port}/?directConnection=true&retryWrites=false"
            result = subprocess.run([binary, uri], input=arg, cwd=root, env=driver.adapter_env(binary),
                                    capture_output=True, timeout=25)
        except subprocess.TimeoutExpired as error:
            raise Violation("KMS transport deadline") from error
        finally:
            server.shutdown()
            observer.join()
    if result.returncode or server.failed:
        raise Violation("KMS transport observation incomplete")
    actual, = driver.decode_results(result.stdout, 1)
    if actual["events"]:
        raise Violation("unexpected key operation command")
    return {**state, **actual}


def observe(binary, port, plan):
    if (Path(binary).name != vault_build.ADAPTER or type(port) is not int or not 0 < port <= 65535
            or not any(same_pattern(plan, p) for p in model.histories())):
        raise ValueError("unregistered KMIP transport test")
    sample = run(binary, port, plan.steps[0].request)
    with wire.connect(port) as connection:
        reply = oidc_target.command(connection, {"find": "keys", "filter": {}, "projection": {"_id": 1},
                                                 "$db": "fixture"})
    if reply.get("ok") != 1 or reply.get("cursor", {}).get("id") != 0:
        raise Violation("incomplete key vault state")
    return {**sample, "stored": len(reply["cursor"]["firstBatch"])}


def validate(step, sample, compared):
    counts = ("callbacks", "streams", "accepted", "tunnels", "clients", "requests", "stored")
    if (compared or type(sample) is not dict or set(sample) != set(step.expect.fields)
            or any(type(sample[k]) is not bool for k in ("success", "error"))
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or sample["events"] != []
            or any(type(sample[k]) is not list or any(n not in (HOST, "localhost", "other") for n in sample[k])
                   for k in ("names", "proxyNames"))
            or not sample["requests"] <= sample["clients"] <= sample["accepted"]
            or sample["streams"] > sample["callbacks"] or sample["tunnels"] > sample["accepted"]):
        raise ValueError("invalid KMIP receipt")


def summarize(records, tasks, observed):
    programs = [SimpleNamespace(name=p.name, steps=p.steps, suite=model.SUITE)
                for p in tasks if type(p) is key_vault.Program and p.steps[0].request.get("kmipStream") is True]
    result = deadline_samples.compare(records, programs, observed, [], model.SUITE, validate)
    if len(records) != len(programs):
        raise ValueError("incomplete KMIP observations")
    return result
