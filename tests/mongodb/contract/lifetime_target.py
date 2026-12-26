"""Observe the PyMongo connection life cycle on a dedicated loopback deployment."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import socket
import sys
import threading

from mongo80 import pool_lifetime as model
from mongo80.terms import same_pattern
import deadline_samples


def derive(events):
    created, ready, closed = [], [], []
    outstanding, borrowed, in_use = set(), set(), set()
    peak = first = at_close = returned = 0
    identities = {}
    order = True
    pool_closed = False
    for index, (kind, key, worker) in enumerate(events):
        if kind == "created":
            created.append(key)
            outstanding.add(key)
            peak = max(peak, len(outstanding))
        elif kind == "ready":
            if not ready:
                first = len(outstanding)
            order &= key in outstanding
            outstanding.discard(key)
            ready.append(key)
        elif kind == "out":
            order &= not pool_closed and key in ready and key not in in_use and key not in closed
            in_use.add(key)
            if worker >= 0:
                borrowed.add(key)
                identities[worker] = key
        elif kind == "in":
            order &= key in in_use
            in_use.discard(key)
            if worker >= 0:
                returned += 1
                order &= identities.get(worker) == key
        elif kind == "closed":
            order &= key not in in_use
            closed.append(key)
        elif kind == "pool":
            pool_closed = True
            at_close = index

    def positions(name):
        return {k: i for i, (t, k, _) in enumerate(events) if t == name}

    closure = positions("closed")
    sockets = positions("socket")
    distinct = set(created)
    return {"peak": peak, "firstWave": first, "opened": len(created), "released": returned,
            "createdOnce": len(created) == len(distinct) and Counter(created) == Counter(ready)
                           and distinct == borrowed and not outstanding
                           and set(identities) == set(range(len(created))),
            "closedOnce": sum(t == "pool" for t, _, _ in events) == 1 and Counter(closed) == Counter(created),
            "idleBeforeClose": sum(i < at_close for i in closure.values()),
            "heldAfterClose": sum(i > at_close for i in closure.values()),
            "checkedInBeforeClose": order and not in_use,
            "socketCount": len(sockets),
            "eventBeforeTeardown": bool(sockets) and Counter(k for t, k, _ in events if t == "socket")
                                   == Counter(closed) and all(closure[k] < i for k, i in sockets.items())}


@contextmanager
def teardown(enabled, address, local, condition, sockets, events):
    """Observe client socket disposal in the calling threads without replacing socket methods."""
    if not enabled:
        yield
        return
    old = sys.getprofile()

    def trace(frame, kind, arg):
        if old is not None:
            old(frame, kind, arg)
        if kind == "c_return" and getattr(arg, "__name__", None) == "connect":
            sock = getattr(arg, "__self__", None)
            if isinstance(sock, socket.socket) and getattr(local, "opening", None) is not None:
                try:
                    peer = sock.getpeername()
                except OSError:
                    return
                if peer == address:
                    with condition:
                        sockets[id(sock)] = local.opening
        if kind == "call" and frame.f_code is socket.socket.close.__code__:
            sock = frame.f_locals["self"]
            with condition:
                key = sockets.pop(id(sock), None)
                if key is not None:
                    events.append(["socket", key, getattr(local, "worker", -1)])

    sys.setprofile(trace)
    try:
        yield
    finally:
        sys.setprofile(old)


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered pool lifecycle")
    from pymongo import MongoClient, monitoring
    from pymongo.errors import InvalidOperation, PyMongoError

    address = ("127.0.0.1", ports[0])
    n, held = req["options"]["maxPoolSize"], req["held"]
    maximum = req["options"].get("maxConnecting", 2)
    ids = threading.local()
    changed = threading.Condition()
    opening, release, finish = threading.Event(), threading.Event(), threading.Event()
    checks = {"addresses": True, "allReady": True, "reasons": True, "rejected": False}
    timeline, sockets, callers = [], {}, set()

    def record(kind, event):
        with changed:
            checks["addresses"] &= event.address == address
            key = getattr(event, "connection_id", 0)
            timeline.append([kind, key, getattr(ids, "worker", -1)])
            changed.notify_all()

    class Events(monitoring.ConnectionPoolListener):
        def pool_closed(self, event):
            record("pool", event)

        def connection_created(self, event):
            ids.opening = event.connection_id
            record("created", event)
            if not opening.wait(6):
                checks["allReady"] = False

        def connection_ready(self, event):
            ids.opening = None
            record("ready", event)

        def connection_checked_out(self, event):
            record("out", event)

        def connection_checked_in(self, event):
            record("in", event)

        def connection_closed(self, event):
            checks["reasons"] &= event.reason == "poolClosed"
            record("closed", event)

        def connection_check_out_started(self, event):
            record("start", event)

        def connection_check_out_failed(self, event):
            record("failed", event)

        def pool_created(self, event):
            pass

        pool_ready = pool_cleared = pool_created

    class Commands(monitoring.CommandListener):
        def started(self, event):
            if event.command_name != "find":
                return
            with changed:
                worker = getattr(ids, "worker", -1)
                checks["addresses"] &= (event.connection_id == address and event.database_name == model.DB
                                        and event.command.get("find") == model.COLLECTION
                                        and event.command.get("filter") == {"_id": worker})
                callers.add(worker)
                changed.notify_all()
            if not (finish if worker < held else release).wait(8):
                checks["allReady"] = False

        def succeeded(self, event):
            pass

        failed = succeeded

    def watch():
        return teardown(req["profile"], address, ids, changed, sockets, timeline)

    def worker(i):
        ids.worker = i
        with watch():
            try:
                return "empty" if coll.find_one({"_id": i}) is None else "other"
            except PyMongoError:
                return "error"

    def count(kind):
        return sum(t == kind and w >= 0 for t, _, w in timeline)

    client = MongoClient(*address, directConnection=True, serverSelectionTimeoutMS=5000,
                         **req["options"], event_listeners=[Events(), Commands()])
    coll = client[model.DB][model.COLLECTION]
    with ThreadPoolExecutor(max_workers=n) as pool:
        jobs = [pool.submit(worker, i) for i in range(n)]
        try:
            with changed:
                checks["allReady"] &= changed.wait_for(lambda: count("created") >= maximum and count("start") >= n, 3)
            opening.set()
            with changed:
                checks["allReady"] &= changed.wait_for(lambda: len(callers) >= n, 3)
            release.set()
            for job in jobs[held:]:
                job.result(timeout=6)
            with watch():
                client.close()
                try:
                    coll.find_one({"_id": -1})
                except InvalidOperation:
                    checks["rejected"] = True
        finally:
            opening.set()
            release.set()
            finish.set()
            client.close()
        outcomes = [job.result(timeout=6) for job in jobs]
    return {**checks, **derive(timeline), "events": timeline, "results": outcomes}


def validate(step, sample, compared):
    n = step.request["options"]["maxPoolSize"]
    flags = {"addresses", "allReady", "reasons", "rejected", "createdOnce", "closedOnce",
             "checkedInBeforeClose", "eventBeforeTeardown"}
    numbers = {"peak", "firstWave", "opened", "released", "idleBeforeClose", "heldAfterClose", "socketCount"}
    events = {"start", "created", "ready", "out", "in", "failed", "pool", "closed", "socket"}
    if (type(sample) is not dict or set(sample) != flags | numbers | {"results", "events"}
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in numbers)
            or type(sample["results"]) is not list or len(sample["results"]) != n
            or any(r not in ("empty", "error", "other") for r in sample["results"])
            or type(sample["events"]) is not list or any(
                type(e) is not list or len(e) != 3 or type(e[0]) is not str or e[0] not in events
                or type(e[1]) is not int or e[1] < 0 or type(e[2]) is not int or not -1 <= e[2] < n
                for e in sample["events"])
            or any(sample[k] != v for k, v in derive(sample["events"]).items())):
        raise ValueError("invalid connection lifetime")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete connection lifetime run")
    return result
