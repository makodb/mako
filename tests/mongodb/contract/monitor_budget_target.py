"""Delay only intact monitoring replies from a private standalone. Do not edit frames."""

from collections import defaultdict
from contextlib import contextmanager
import select
import socketserver
import struct
import threading

from ports import available_port
import bsoncodec
import deadline_samples
import loss
from mongo80 import monitor_deadlines as model
from mongo80.terms import Violation, same_pattern
import monitor_relay
import pool_relay
import wire


def classify(frame, protocol):
    """The first handshake is excluded. Only ordinary application reads use find."""
    if loss.command(frame) is None:
        reader = bsoncodec.Reader(frame)
        reader.take(20)
        if reader.cstring("database") != "admin.$cmd":
            raise Violation("not a monitoring query")
        reader.take(8)
        command = reader.document()
        if reader.pos != reader.end:
            raise Violation("additional legacy payload")
    else:
        command = bsoncodec.decode(frame[21:])
    name = next(iter(command))
    limit = command.get("maxTimeMS")
    if name in ("hello", "isMaster", "ismaster"):
        kind = "poll" if protocol == "poll" else "stream" if "topologyVersion" in command else "rtt"
        return kind, limit
    if name == "find" and command[name] == model.COLLECTION and command.get("$db") == model.DB:
        return "find", limit
    if name == "endSessions":
        return "end", None
    raise Violation("unexpected operation on the monitor relay")


def roles(protocol):
    return ("poll",) if protocol == "poll" else ("stream", "rtt")


def summary(protocol, delayed, log):
    want = roles(protocol)
    lanes = ["find", *want]
    used = {k: {row[1] for row in log if row[0] == k} for k in lanes}
    sequences = defaultdict(list)
    for role, conn, limit, duration in log:
        sequences[role, conn].append((limit, duration))
    delays, continued = [], True
    for k in delayed:
        observations = [seq for (kind, _), seq in sequences.items() if k == kind and seq[0][1] is not None]
        delays.append(observations[0][0][1] if observations else None)
        continued &= len(observations) == 1 and len(observations[0]) >= 2
    continued &= all(sum(len(seq) for (role, _), seq in sequences.items() if role == k) >= 2 for k in want)
    reads = [v for k, _, v, _ in log if k == "find"]
    return {"delays": delays, "continued": continued,
            "findLimit": reads[0] if len(reads) == 1 else -1,
            "monitorBudget": any(k in want and v is not None for k, _, v, _ in log),
            "stable": all(len(used[k]) == 1 for k in lanes),
            "separate": all(used[k].isdisjoint(used[other]) for i, k in enumerate(lanes) for other in lanes[:i])}


class Relay(socketserver.BaseRequestHandler):
    def handle(self):
        server = self.server
        self.request.settimeout(7)
        with server.changed:
            server.count += 1
            lane = server.count
        try:
            with wire.connect(server.port) as upstream:
                greeting = loss.frame(self.request)
                if not greeting:
                    return
                pool_relay.greeting(greeting, model.APP)
                upstream.sendall(greeting)
                reply = loss.frame(upstream)
                if not reply:
                    return
                self.request.sendall(reply)
                active = None
                while not server.done.is_set():
                    ready = select.select((self.request, upstream), (), (), 0.15)[0]
                    if self.request in ready:
                        msg = loss.frame(self.request)
                        if msg is None:
                            return
                        active = classify(msg, server.protocol)
                        upstream.sendall(msg)
                    if upstream in ready:
                        frame = loss.frame(upstream)
                        if not frame or server.done.is_set():
                            return
                        if active is None:
                            raise Violation("unsolicited monitoring reply")
                        role, limit = active
                        with server.changed:
                            delayed = role in server.delay and role not in server.claimed
                            if delayed:
                                server.claimed.add(role)
                        duration = int(monitor_relay.delay(model.DELAY)) if delayed else None
                        self.request.sendall(frame)
                        with server.changed:
                            if role != "end" and not server.done.is_set():
                                server.log.append([role, lane, None if limit is None else int(limit), duration])
                                server.changed.notify_all()
                        if role != "stream" or not struct.unpack_from("<I", frame, 16)[0] & 2:
                            active = None
        except (OSError, ValueError, Violation, struct.error, TypeError):
            with server.changed:
                if not server.done.is_set():
                    server.invalid = True
                    server.changed.notify_all()


@contextmanager
def observe_replies(port, req):
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Relay) as server:
        server.port, server.count = port, 0
        server.protocol = req["options"]["serverMonitoringMode"]
        server.delay, server.claimed = req["delay"], set()
        server.log, server.invalid = [], False
        server.changed, server.done = threading.Condition(), threading.Event()
        thread = threading.Thread(target=server.serve_forever, kwargs={"poll_interval": 0.05})
        thread.start()
        try:
            yield server
        finally:
            server.done.set()
            server.shutdown()
            thread.join(4)


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered monitor deadline")
    from pymongo import MongoClient, monitoring
    from pymongo.errors import PyMongoError

    class Events(monitoring.ServerHeartbeatListener):
        def __init__(self):
            self.failures = 0

        def failed(self, event):
            if not server.done.is_set():
                self.failures += 1

        def started(self, event):
            pass

        succeeded = started

    events = Events()
    with observe_replies(ports[0], req) as server:
        with MongoClient(*server.server_address, **req["options"], event_listeners=[events]) as client:
            try:
                row = client[model.DB][model.COLLECTION].find_one({"_id": 5})
                result = "empty" if row is None else "other"
            except PyMongoError as exc:
                result = "timeout" if exc.timeout else "error"
            with server.changed:
                def complete():
                    counts = [row[0] for row in server.log]
                    return (counts.count("find") and all(counts.count(k) >= 2 for k in roles(server.protocol)))
                server.changed.wait_for(complete, timeout=5)
                server.done.set()
        log = server.log
        return {**summary(server.protocol, req["delay"], log), "log": log, "read": result,
                "invalid": server.invalid, "failed": events.failures}


def validate(step, sample, compared):
    protocol = step.request["options"]["serverMonitoringMode"]
    flags = {"invalid", "separate", "continued", "stable", "monitorBudget"}
    if (type(sample) is not dict or set(sample) != flags | {"read", "delays", "findLimit", "failed", "log"}
            or any(type(sample[k]) is not bool for k in flags)
            or sample["read"] not in ("empty", "other", "timeout", "error")
            or type(sample["failed"]) is not int or sample["failed"] < 0
            or sample["findLimit"] is not None and type(sample["findLimit"]) is not int
            or type(sample["delays"]) is not list or any(
                v is not None and type(v) is not int for v in sample["delays"])
            or type(sample["log"]) is not list or any(
                type(row) is not list or len(row) != 4 or row[0] not in ("find", *roles(protocol))
                or row[3] is not None and row[0] not in step.request["delay"]
                or type(row[1]) is not int or row[1] <= 0 or any(
                    v is not None and (type(v) is not int or v < 0) for v in row[2:]) for row in sample["log"])
            or any(sum(r[3] is not None and r[0] == k for r in sample["log"]) > 1 for k in step.request["delay"])
            or any(sample[k] != v for k, v in summary(protocol, step.request["delay"], sample["log"]).items())):
        raise ValueError("invalid monitor observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete monitor deadline run")
    return result
