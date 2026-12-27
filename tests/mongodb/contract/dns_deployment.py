"""Disposable deployments for the driver's initial discovery specification."""

from contextlib import contextmanager
from pathlib import Path
import secrets
import subprocess
import time

import balance_proxy
import dns_network
import transport


REPLICA = (27017, 27018, 27019)
ROUTERS = (27017, 27018)
PROXY = (27050, 27051)
CONFIG = 27040


@contextmanager
def processes():
    children = []

    def start(args, directory):
        directory.mkdir()
        with (directory / "startup.log").open("wb") as log:
            child = subprocess.Popen(args, stdout=log, stderr=log)
        children.append(child)
        return child

    try:
        yield start
        if any(p.poll() is not None for p in children):
            raise RuntimeError("DNS fixture process exited early")
    finally:
        for p in children:
            if p.poll() is None:
                p.terminate()
        timed_out = False
        for p in children:
            try:
                p.wait(timeout=25)
            except subprocess.TimeoutExpired:
                p.kill()
                p.wait(timeout=5)
                timed_out = True
        if timed_out:
            raise RuntimeError("DNS fixture shutdown timed out")


def direct(port, ca):
    import pymongo

    return pymongo.MongoClient("127.0.0.1", port, directConnection=True, tls=True, tlsCAFile=str(ca),
                               connectTimeoutMS=2000, serverSelectionTimeoutMS=6000, socketTimeoutMS=12000)


def wait(port, ca, child, ready, *, timeout=45):
    import pymongo.errors

    with direct(port, ca) as client:
        end = time.monotonic() + timeout
        while child.poll() is None and time.monotonic() < end:
            try:
                response = client.admin.command("hello")
            except pymongo.errors.ConnectionFailure:
                continue
            if ready(response):
                return
            time.sleep(0.1)
    raise RuntimeError(f"DNS fixture at loopback port {port} was not ready")


def arguments(directory, ca, server, port, key, *, router=False):
    options = ["--port", str(port), "--bind_ip", "127.0.0.1", "--nounixsocket",
               "--logpath", directory / "server.log", "--tlsCAFile", ca, "--tlsCertificateKeyFile", server,
               "--tlsAllowConnectionsWithoutCertificates", "--tlsMode", "requireTLS" if router else "preferTLS"]
    if key:
        options.extend(["--keyFile", key])
    return options


def verify_access(ports, ca, authorized):
    """Verify the access-control setting, independently of successful anonymous ping."""
    import pymongo.errors

    for port in ports:
        with direct(port, ca) as client:
            try:
                client.admin.command("listDatabases", nameOnly=True, authorizedDatabases=False)
            except pymongo.errors.OperationFailure as error:
                if error.code != 13 or not authorized:
                    raise
            else:
                if authorized:
                    raise RuntimeError("access control was not enforced")


@contextmanager
def deployment(root, mongod, mongos, *, sharded, authorized):
    dns_network.isolated()
    root = Path(root)
    root.mkdir(mode=0o700)
    ca, server = transport.issue(root / "tls", dns_fixture=True)
    key = None
    if authorized:
        key = root / "member.key"
        key.touch(mode=0o600, exist_ok=False)
        key.write_text(secrets.token_hex(48))

    ports = (CONFIG,) if sharded else REPLICA
    name = "dnsconfig" if sharded else "repl0"
    with processes() as start:
        members = {}
        for port in ports:
            directory = root / str(port)
            args = [mongod, *arguments(directory, ca, server, port, key),
                    "--wiredTigerCacheSizeGB", "0.25", "--dbpath", directory, "--replSet", name, "--oplogSize", "64"]
            if sharded:
                args.append("--configsvr")
            members[port] = start(args, directory)
        for port, member in members.items():
            wait(port, ca, member, lambda reply: reply.get("ok") == 1)
        config = {"_id": name, "members": [{"_id": i, "host": f"localhost:{p}"} for i, p in enumerate(ports)]}
        if sharded:
            config["configsvr"] = True
        with direct(ports[0], ca) as client:
            client.admin.command("replSetInitiate", config)
        for port, member in members.items():
            wait(port, ca, member, lambda r: r.get("isWritablePrimary") or r.get("secondary"))
        # Members may all be secondaries during the first election.
        wait(ports[0], ca, members[ports[0]], lambda r: r.get("isWritablePrimary") or r.get("primary"))
        if not sharded:
            verify_access(REPLICA, ca, authorized)
            yield ca
            return

        with processes() as launch:
            routers = {}
            for port, lb in zip(ROUTERS, PROXY, strict=True):
                directory = root / str(port)
                args = [mongos, *arguments(directory, ca, server, port, key, router=True),
                        "--configdb", f"{name}/localhost:{CONFIG}", "--setParameter", "enableTestCommands=1",
                        "--setParameter", f"loadBalancerPort={lb}", "--setParameter",
                        "mongosShutdownTimeoutMillisForSignaledShutdown=250"]
                routers[port] = launch(args, directory)
            for port, child in routers.items():
                wait(port, ca, child, lambda r: r.get("msg") == "isdbgrid")
            verify_access(ROUTERS, ca, authorized)
            with balance_proxy.listener(PROXY, dns_fixture=True):
                yield ca
