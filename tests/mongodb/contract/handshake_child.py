"""Isolated PyMongo process. The environment is set before importing either wheel."""

import hashlib
import json
from pathlib import Path
import sys
import time


def updates(port, req):
    from pymongo import MongoClient
    from pymongo.driver_info import DriverInfo

    options = {"driver": DriverInfo(*req["initial"])} if req["initial"] else {}
    pings, appends = [], []
    with MongoClient("127.0.0.1", port, directConnection=True, serverMonitoringMode="poll",
                     serverSelectionTimeoutMS=4000, connectTimeoutMS=4000, socketTimeoutMS=4000, connect=False,
                     maxIdleTimeMS=req["idleMS"], **options) as client:
        for i, phase in enumerate(req["phases"]):
            if i:
                time.sleep(req["waitMS"] / 1000)
            accepted = []
            for values in phase:
                try:
                    client.append_metadata(DriverInfo(*values))
                except ValueError:
                    accepted.append(False)
                    time.sleep(req["afterErrorMS"] / 1000)
                else:
                    accepted.append(True)
            appends.append(accepted)
            pings.append(client.admin.command("ping").get("ok") == 1)
    print(json.dumps({"ping": pings, "appends": appends}))


def selection(req):
    import socket
    from pymongo import MongoClient, monitoring
    from pymongo.errors import ServerSelectionTimeoutError

    class Commands(monitoring.CommandListener):
        starts = 0

        def started(self, event):
            if event.command_name == "ping":
                self.starts += 1

        def succeeded(self, event):
            pass

        failed = succeeded

    lookups = []

    def unresolved(host, port, *args, **kwargs):
        lookups.append(host)
        raise socket.gaierror(socket.EAI_NONAME, "unresolvable test name")

    # This process runs exactly one selection against the published
    # unavailable seed. No host resolver or external endpoint is used.
    socket.getaddrinfo = unresolved
    events = Commands()
    timed_out = False
    with MongoClient(req["invalidURI"], event_listeners=[events], **req["options"]) as client:
        start = time.monotonic_ns()
        try:
            client.admin.command(req["command"])
        except ServerSelectionTimeoutError:
            timed_out = True
        elapsed = (time.monotonic_ns() - start + 999) // 1000
    print(json.dumps({"elapsedUS": elapsed, "serverSelectionTimeout": timed_out, "pingStarts": events.starts,
                      "localNameError": bool(lookups) and set(lookups) == {"invalid"}}))


def oidc_constructor(request):
    """Use the published URI literally, with no resolution, connection or identity provider."""
    from pymongo import MongoClient
    from pymongo.auth_oidc import OIDCCallback
    from pymongo.errors import ConfigurationError

    base = "mongodb+srv://example.com/?authMechanism=MONGODB-OIDC"
    property_text = "&authMechanismProperties=ALLOWED_HOSTS:%5B%22example.com%22%5D"
    if request not in ({"case": "1.7srv", "oidcConstructor": True, "uri": base + property_text},
                       {"case": "1.7control", "oidcConstructor": True, "uri": base}):
        raise ValueError("unregistered OIDC constructor")

    class Guard(OIDCCallback):
        invoked = 0

        def fetch(self, context):
            self.invoked += 1
            raise RuntimeError("unexpected callback at construction")

    attempts = []

    def local_only(event, args):
        if event.startswith("socket.") and event not in ("socket.__new__", "socket.gethostname"):
            attempts.append(event)
            raise RuntimeError("network unavailable in URI construction")

    # The guard is process-local. It cannot affect other observers.
    sys.addaudithook(local_only)
    guard = Guard()
    try:
        client = MongoClient(request["uri"], connect=False, authMechanismProperties={"OIDC_HUMAN_CALLBACK": guard})
    except ConfigurationError:
        result = "config"
    else:
        client.close()
        result = "created"
    if attempts:
        raise RuntimeError("URI construction tried to access the network")
    print(json.dumps({"result": result, "callbacks": guard.invoked}))


def main():
    port, mongo, pymongo_hash, dns, dns_hash = sys.argv[1:]
    for path, digest in ((mongo, pymongo_hash), (dns, dns_hash)):
        if hashlib.sha256(Path(path).read_bytes()).hexdigest() != digest:
            raise ValueError("unexpected handshake observer wheel")
    sys.path[:0] = [mongo, dns]
    from pymongo import MongoClient
    request = sys.stdin.buffer.read()
    if request:
        decoded = json.loads(request)
        if "oidcConstructor" in decoded:
            return oidc_constructor(decoded)
        if "invalidURI" in decoded:
            return selection(decoded)
        return updates(int(port), decoded)
    with MongoClient("127.0.0.1", int(port), directConnection=True, serverMonitoringMode="poll",
                     serverSelectionTimeoutMS=4000, connectTimeoutMS=4000, socketTimeoutMS=4000) as client:
        hello = client.admin.command("hello")
        if hello.get("ok") != 1 or hello.get("isWritablePrimary") is not True:
            raise ValueError("unexpected response to explicit hello")
    print("hello")


if __name__ == "__main__":
    main()
