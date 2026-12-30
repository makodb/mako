"""Observe a single application socket. Split only intact replies from a local server."""

from contextlib import contextmanager
import socket
import socketserver
import sys
import threading
import time

from ports import available_port
import bsoncodec
import deadline_samples
import loss
from mongo80 import socket_deadlines as model
from mongo80.terms import Violation, same_pattern
import monitor_relay
import pool_relay
import wire


def find_key(frame):
    name = loss.command(frame)
    if name in (None, "ping", "hello", "isMaster", "ismaster", "endSessions"):
        return None
    if name != "find":
        raise Violation("unexpected request on the application socket")
    body = bsoncodec.decode(frame[21:])
    key = body["filter"]["_id"]
    if (body.get("find") != model.COLLECTION or body.get("$db") != model.DB
            or type(key) is not int or key not in (5, 6)):
        raise Violation("unexpected deadline read")
    return key


def split(frame, lengths):
    start = 0
    for count in lengths:
        if not 0 < count < len(frame) - start:
            raise Violation("invalid reply boundary")
        yield frame[start:start + count]
        start += count
    yield frame[start:]


class Relay(socketserver.BaseRequestHandler):
    def handle(self):
        svc = self.server
        self.request.settimeout(6)
        with svc.lock:
            svc.ordinal += 1
            channel = svc.ordinal
        try:
            with wire.connect(svc.port) as server:
                first = True
                while (frame := loss.frame(self.request)) is not None:
                    if first:
                        pool_relay.greeting(frame, model.APP)
                        first, key = False, None
                    else:
                        key = find_key(frame)
                    server.sendall(frame)
                    if key is not None:
                        with svc.lock:
                            svc.order.append([key, channel])
                    response = loss.frame(server)
                    if not response:
                        return
                    lengths = svc.request_options["fragments"] if key == 5 else []
                    for index, part in enumerate(split(response, lengths)):
                        if lengths:
                            monitor_relay.delay(svc.request_options["delays"][index])
                        self.request.sendall(part)
        except (ConnectionResetError, BrokenPipeError):
            # A response can be in flight when the client closes the socket.
            return
        except (OSError, ValueError, Violation, TypeError, KeyError):
            svc.invalid = True


@contextmanager
def relay(port, req):
    with socketserver.ThreadingTCPServer(("127.0.0.1", available_port()), Relay) as svc:
        svc.port, svc.request_options = port, req
        svc.invalid, svc.ordinal, svc.order, svc.lock = False, 0, [], threading.Lock()
        task = threading.Thread(target=svc.serve_forever, kwargs={"poll_interval": 0.05})
        task.start()
        try:
            yield svc
        finally:
            svc.shutdown()
            task.join(4)


@contextmanager
def profile(address, mode, clocks):
    previous = sys.getprofile()

    def trace(frame, event, fn):
        if previous is not None:
            previous(frame, event, fn)
        if event not in ("c_call", "c_return"):
            return
        name = getattr(fn, "__name__", None)
        if name not in ("sendall", "send", "recv_into", "recv"):
            return
        sock = getattr(fn, "__self__", None)
        if not isinstance(sock, socket.socket):
            return
        try:
            endpoint = sock.getpeername()
        except OSError:
            return
        if endpoint != address:
            return
        sending = name.startswith("send")
        if event == "c_call":
            value = sock.gettimeout()
            stamp = (time.monotonic_ns() - clocks["start"]) // 1000000
            clocks["send" if sending else "recv"].append([stamp, None if value is None else round(value * 1000)])
        elif sending:
            if mode == "written" and not clocks["pausedMS"]:
                clocks["pausedMS"] = int(monitor_relay.delay(model.STALL))
        else:
            clocks["received"] += 1

    sys.setprofile(trace)
    try:
        yield
    finally:
        sys.setprofile(previous)


def within(limit, samples):
    if not limit:
        return all(t is None for _, t in samples)
    return all(t is not None and t > 0 and 0 <= elapsed <= limit and t + elapsed <= limit + 30
               for elapsed, t in samples)


def derive(req, sample):
    limits = req["options"].get("timeoutMS")
    events = sample["pool"]
    out = [i for e, i, phase in events if e == "out" and phase == "primary"]
    returned = [i for e, i, phase in events if e == "in" and phase == "primary"]
    next_ids = [i for e, i, phase in events if e == "out" and phase == "control"]
    order = sample["order"]
    seen = [k for k, _ in order]
    same = out == next_ids
    consistent = seen == [6] or seen == [5, 6] and ((order[0][1] == order[1][1]) == same)
    return {"writes": len(sample["send"]), "reads": len(sample["recv"]), "checkout": len(out) == 1,
            "returned": len(returned) == 1 and out == returned,
            "closed": any(e == "close" and i in out for e, i, _ in events),
            "sameConnection": same, "serverReads": sum(key == 5 for key, _ in order),
            "fresh": consistent and len(next_ids) == 1,
            "writeBudget": within(limits, sample["send"]), "readBudget": within(limits, sample["recv"])}


def exercise(svc, req):
    from bson.codec_options import CodecOptions, TypeEncoder, TypeRegistry
    from pymongo import MongoClient, monitoring, timeout
    from pymongo.errors import PyMongoError

    mode = req["mode"]
    phase = None
    events = []
    clocks = {"send": [], "recv": [], "pausedMS": 0, "received": 0}

    class Marker:
        pass

    class Slow(TypeEncoder):
        python_type = Marker

        def transform_python(self, value):
            if not clocks["pausedMS"]:
                clocks["pausedMS"] = int(monitor_relay.delay(model.STALL))
            return 5

    class Pool(monitoring.ConnectionPoolListener):
        def record(self, kind, event):
            if phase:
                events.append([kind, event.connection_id, phase])

        def connection_checked_out(self, event):
            self.record("out", event)

        def connection_checked_in(self, event):
            self.record("in", event)

        def connection_closed(self, event):
            self.record("close", event)

        def pool_created(self, event):
            pass

        pool_ready = pool_closed = pool_cleared = pool_created
        connection_check_out_started = connection_check_out_failed = pool_created
        connection_created = connection_ready = pool_created

    with MongoClient(*svc.server_address, **req["options"], event_listeners=[Pool()]) as client:
        client.admin.command({"ping": 1})
        options = CodecOptions(type_registry=TypeRegistry([Slow()]))
        coll = client[model.DB].get_collection(model.COLLECTION, codec_options=options)
        phase = "primary"
        clocks["start"] = time.monotonic_ns()
        try:
            with profile(svc.server_address, mode, clocks):
                row = coll.find_one({"_id": Marker() if mode == "encoder" else 5})
            result = "empty" if row is None else "other"
        except PyMongoError as exc:
            result = "timeout" if exc.timeout else "error"
        elapsed = (time.monotonic_ns() - clocks.pop("start")) // 1000000
        phase = "control"
        try:
            with timeout(2):
                recovered = coll.find_one({"_id": 6}) is None
        except PyMongoError:
            recovered = False
        phase = None
    return {**clocks, "result": result, "pool": events, "recovered": recovered, "elapsedMS": elapsed}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered application deadline")
    with relay(ports[0], req) as svc:
        sample = exercise(svc, req)
    sample["readReturns"] = sample.pop("received")
    sample.update(invalid=svc.invalid, order=svc.order)
    return {**sample, **derive(req, sample)}


def validate(step, sample, compared):
    flags = {"checkout", "returned", "closed", "sameConnection", "invalid", "recovered", "fresh",
             "writeBudget", "readBudget"}
    metrics = {"serverReads", "writes", "reads", "pausedMS", "elapsedMS", "readReturns"}
    entries = {"order", "send", "recv", "pool"}
    if (type(sample) is not dict or set(sample) != flags | metrics | entries | {"result"}
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in metrics)
            or any(type(sample[k]) is not list for k in entries)
            or sample["result"] not in ("empty", "other", "error", "timeout")
            or any(type(row) is not list or len(row) != 2 or type(row[0]) is not int or row[0] not in (5, 6)
                   or type(row[1]) is not int or row[1] <= 0 for row in sample["order"])
            or any(type(row) is not list or len(row) != 3 or row[0] not in ("in", "out", "close")
                   or type(row[1]) is not int or row[1] <= 0 or row[2] not in ("primary", "control")
                   for row in sample["pool"])
            or any(type(row) is not list or len(row) != 2 or type(row[0]) is not int or row[0] < 0
                   or row[1] is not None and (type(row[1]) is not int or row[1] < 0)
                   for kind in ("send", "recv") for row in sample[kind])
            or sample["readReturns"] > sample["reads"]
            or any(sample[k] != v for k, v in derive(step.request, sample).items())):
        raise ValueError("invalid socket deadline sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete socket observations")
    return result
