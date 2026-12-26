"""A small unified-test setup phase over public PyMongo discovery and pool callbacks."""

from contextlib import contextmanager
import json
import logging
import threading
import time

from mongo80 import pool_preparation as model
from mongo80.terms import same_pattern
import deadline_samples


CHANNELS = ("sdam", "cmap", "connections", "topology")


class Window:
    def __init__(self, ports, client):
        self.ports = ports
        self.minimum = client["uriOptions"]["minPoolSize"]
        self.timeout = client.get("awaitMinPoolSizeMS") if self.minimum else None
        self.found = {}
        self.ready = {p: set() for p in ports}
        self.ignored = set()
        self.visible = []
        self.changed = threading.Condition()
        self.release = threading.Event()
        self.held = threading.Event()
        self.start = self.end = None
        self.early = 0

    def record(self, channel, action, port, value=None):
        with self.changed:
            if port not in self.ports:
                return
            if self.end is None and self.timeout is not None:
                self.ignored.add(channel)
                if action == "ping":
                    self.early += 1
            else:
                self.visible.append((time.monotonic_ns(), channel, action))
            if action == "hello":
                self.found[port] = value
            elif action == "ready":
                self.ready[port].add(value)
            elif action == "close":
                self.ready[port].discard(value)
            elif action == "clear":
                self.ready[port].clear()
            self.changed.notify_all()

    def populated(self):
        return (len(self.found) == len(self.ports)
                and all(not serves or len(self.ready[p]) >= self.minimum for p, serves in self.found.items()))

    def prepare(self):
        with self.changed:
            if self.timeout is None:
                self.end = self.start
                return "skipped"
            limit = self.start + self.timeout * 1000000
            while not self.populated():
                remaining = limit - time.monotonic_ns()
                if remaining <= 0:
                    raise TimeoutError("minPoolSize unavailable before the requested deadline")
                self.changed.wait(remaining / 1e9)
            if time.monotonic_ns() > limit:
                raise TimeoutError("pool preparation exceeded the requested deadline")
            self.end = time.monotonic_ns()
            return "ready"

    def capture(self, result):
        with self.changed:
            end = self.end or time.monotonic_ns()
            return {"result": result, "held": self.held.is_set(), "earlyPings": self.early,
                    "ignored": {k: k in self.ignored for k in CHANNELS},
                    "waitedUS": (end - self.start) // 1000 if self.timeout is not None else 0,
                    "ready": [len(self.ready[p]) for p in self.ports],
                    "discovered": [self.found.get(p, False) for p in self.ports]}


def listeners(window, block):
    from pymongo import monitoring

    class Heartbeats(monitoring.ServerHeartbeatListener):
        def started(self, event):
            window.record("sdam", "checking", event.connection_id[1])

        def failed(self, event):
            window.record("sdam", "failed", event.connection_id[1])

        def succeeded(self, event):
            hello = event.reply.document
            serves = bool(hello.get("isWritablePrimary") or hello.get("ismaster")
                          or hello.get("secondary") or hello.get("msg") == "isdbgrid")
            window.record("sdam", "hello", event.connection_id[1], serves and not hello.get("arbiterOnly", False))

    class Pool(monitoring.ConnectionPoolListener):
        def pool_created(self, event):
            window.record("cmap", "pool", event.address[1])

        def pool_cleared(self, event):
            window.record("cmap", "clear", event.address[1])

        def connection_created(self, event):
            window.record("cmap", "create", event.address[1])
            if block:
                window.held.set()
                window.release.wait(8)

        def connection_ready(self, event):
            window.record("cmap", "ready", event.address[1], event.connection_id)

        def connection_closed(self, event):
            window.record("cmap", "close", event.address[1], event.connection_id)

        def connection_check_out_started(self, event):
            window.record("cmap", "start", event.address[1])

        def connection_checked_out(self, event):
            window.record("cmap", "out", event.address[1])

        def connection_checked_in(self, event):
            window.record("cmap", "in", event.address[1])

        def connection_check_out_failed(self, event):
            window.record("cmap", "failed", event.address[1])

        pool_closed = pool_ready = pool_created

    class Commands(monitoring.CommandListener):
        def started(self, event):
            if event.command_name == "ping":
                window.record("command", "ping", event.connection_id[1])

        def succeeded(self, event):
            pass

        failed = succeeded

    return [Heartbeats(), Pool(), Commands()]


@contextmanager
def capture(window):
    class Records(logging.Handler):
        def emit(self, record):
            data = json.loads(record.getMessage())
            group = "connections" if record.name == "pymongo.connection" else "topology"
            window.record(group, "log", data.get("serverPort"))

    sink = Records()
    settings = {}
    try:
        for name in ("pymongo.connection", "pymongo.topology"):
            logger = logging.getLogger(name)
            settings[logger] = logger.level, logger.propagate
            logger.addHandler(sink)
            logger.propagate = False
            logger.setLevel(logging.DEBUG)
        yield
    finally:
        for logger, (level, propagate) in settings.items():
            logger.removeHandler(sink)
            logger.propagate = propagate
            logger.setLevel(level)
        sink.close()


def observe(ports, req):
    if (not any(same_pattern(req, p.steps[0].request) for p in model.histories())
            or type(ports) is not tuple or len(ports) != req["members"]
            or any(type(p) is not int or not 0 < p < 65536 for p in ports) or len(set(ports)) != len(ports)):
        raise ValueError("unregistered pool preparation")
    from pymongo import MongoClient

    window = Window(ports, req["client"])
    hosts = [f"127.0.0.1:{p}" for p in ports]
    with capture(window):
        window.start = time.monotonic_ns()
        with MongoClient(hosts, connect=window.timeout is not None, directConnection=len(ports) == 1,
                         event_listeners=listeners(window, req["holdCreation"]),
                         serverSelectionTimeoutMS=5000, **req["client"]["uriOptions"]) as client:
            try:
                try:
                    result = window.prepare()
                except TimeoutError:
                    result = "timeout"
                sample = window.capture(result)
            finally:
                window.release.set()
            success = result != "timeout" and client.admin.command(req["command"]).get("ok") == 1
            with window.changed:
                events = window.visible.copy()
    return {**sample, "success": success,
            "checkout": [a for _, c, a in events if c == "cmap" and a in ("start", "out", "in", "failed")],
            "pings": sum(a == "ping" for _, _, a in events),
            "setupLeaks": sum(window.end is None or t < window.end for t, _, _ in events)}


def validate(step, sample, compared):
    flags = {"success", "held"}
    counts = {"waitedUS", "pings", "earlyPings", "setupLeaks"}
    n = step.request["members"]
    if (type(sample) is not dict or set(sample) != flags | counts | {
            "result", "ready", "discovered", "ignored", "checkout"}
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or sample["result"] not in ("skipped", "ready", "timeout")
            or type(sample["ignored"]) is not dict or set(sample["ignored"]) != set(CHANNELS)
            or any(type(b) is not bool for b in sample["ignored"].values())
            or any(type(sample[k]) is not list or len(sample[k]) != n for k in ("ready", "discovered"))
            or any(type(v) is not int or v < 0 for v in sample["ready"])
            or any(type(v) is not bool for v in sample["discovered"])
            or type(sample["checkout"]) is not list
            or any(v not in ("start", "out", "in", "failed") for v in sample["checkout"])):
        raise ValueError("invalid client preparation trace")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete client preparation run")
    return result
