"""Observe initial SRV resolution with a local resolver and one private server."""

from contextlib import contextmanager
from importlib import resources
from pathlib import Path
import socket
import tempfile
from unittest.mock import patch

from mongo80 import srv_validators as model
from mongo80.terms import same_pattern
import deadline_samples


def answer(hosts, ttl=60):
    import dns.rrset
    return dns.rrset.from_text("private.test.", ttl, "IN", "SRV",
                               *(f"0 0 {port} {name}" for name, port in hosts))


@contextmanager
def resolver(owner, respond, routes):
    """Only issue local connections to explicitly registered target/port pairs."""
    from dns import resolver as dns
    calls = {"queries": 0, "resolved": [], "local": True}

    def lookup(name, kind, **kwargs):
        query = str(name).lower().removesuffix(".")
        if kind == "TXT" and query == owner:
            raise dns.NoAnswer()
        if kind == "SRV" and query == "_mongodb._tcp." + owner:
            calls["queries"] += 1
            return respond()
        calls["local"] = False
        raise dns.NXDOMAIN()

    def route(host, port, *args, **kwargs):
        if (host, port) not in routes:
            calls["local"] = False
            raise socket.gaierror("outside the registered test zone")
        if host not in calls["resolved"]:
            calls["resolved"].append(host)
        return [(socket.AF_INET, socket.SOCK_STREAM, socket.IPPROTO_TCP, "", ("127.0.0.1", routes[host, port]))]

    with patch.object(dns, "resolve", lookup), patch.object(socket, "getaddrinfo", route):
        yield calls


@contextmanager
def bundled_suffixes():
    # The wheel is imported without extraction. Its suffix reader expects
    # a real sibling file. Preserve the pinned file and the driver's parser.
    from pymongo import _psl
    with tempfile.TemporaryDirectory() as tmp:
        data = resources.files("pymongo").joinpath("public_suffix_list.dat").read_bytes()
        (Path(tmp) / "public_suffix_list.dat").write_bytes(data)
        with patch.object(_psl, "__file__", str(Path(tmp) / "_psl.py")):
            yield


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered initial SRV program")
    from pymongo import MongoClient, monitoring
    from pymongo.errors import ConfigurationError, PyMongoError
    port = ports[0]
    names = [name.lower().removesuffix(".") for name in req["answers"]]
    routes = {(name, port): port for name in names}
    callbacks = []
    mode = req["mode"]
    failure = ValueError("private validator failure")

    def validator(name):
        callbacks.append(name)
        if mode == "raise":
            raise failure
        if mode == "mixed":
            return name == names[0]
        return {"no": False, "text": "true", "number": 1, "null": None}.get(mode, True)

    class Monitor(monitoring.ServerHeartbeatListener, monitoring.CommandListener):
        heartbeats = 0
        pings = 0

        def started(self, event):
            if getattr(event, "command_name", None) == "ping":
                self.pings += 1

        def succeeded(self, event):
            if isinstance(event, monitoring.ServerHeartbeatSucceededEvent):
                self.heartbeats += 1

        def failed(self, event):
            pass

    listener = Monitor()
    options = {"tls": False, "serverSelectionTimeoutMS": 2000, "connectTimeoutMS": 1500, "connect": True,
               "event_listeners": [listener]}
    if mode not in ("default", "suffix"):
        options["srv_host_validator"] = {"invalid": "yes", "arity": lambda: True}.get(mode, validator)
    if req["suffix"]:
        options["srvAllowedHostsSuffix"] = req["suffix"]
    uri = "mongodb+srv://" + req["owner"] if req["srv"] else f"mongodb://127.0.0.1:{port}"
    outcome, targets, wrapped = "other", [], False
    with bundled_suffixes(), resolver(req["owner"], lambda: answer((n, port) for n in req["answers"]), routes) as calls:
        try:
            with MongoClient(uri, **options) as client:
                reply = client.admin.command("ping")
                targets = sorted(host for host, endpoint in client.nodes if endpoint == port)
                outcome = "ok" if reply["ok"] == 1 else "other"
        except (ConfigurationError, ValueError, TypeError) as exc:
            outcome = "raw" if exc is failure else "validation"
            wrapped = isinstance(exc, PyMongoError) and exc.__cause__ is failure
        except PyMongoError:
            outcome = "connection"
    return {**calls, "accepted": outcome == "ok", "result": outcome, "callbacks": callbacks, "wrapped": wrapped,
            "heartbeats": listener.heartbeats, "pings": listener.pings, "targets": targets}


def validate(step, sample, compared):
    names = {"callbacks", "resolved", "targets"}
    fields = names | {"local", "heartbeats", "queries", "pings", "wrapped", "accepted", "result"}
    if (compared or type(sample) is not dict or set(sample) != fields
            or any(type(sample[k]) is not bool for k in ("local", "wrapped", "accepted"))
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("queries", "heartbeats", "pings"))
            or any(type(sample[k]) is not list or any(type(v) is not str for v in sample[k]) for k in names)
            or sample["result"] not in ("ok", "validation", "connection", "other", "raw")
            or (sample["result"] == "ok") != sample["accepted"]):
        raise ValueError("invalid initial SRV sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete initial SRV selection")
    return result
