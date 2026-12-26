"""Use public monitoring callbacks to hold the sole checkout while waiters arrive."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import nullcontext
import threading
import time

from mongo80 import pool_queue as model
from mongo80.terms import same_pattern
import deadline_samples


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered checkout schedule")
    from pymongo import MongoClient, monitoring, timeout
    from pymongo.errors import PyMongoError

    count = 1 + len(req["limits"])
    arrivals, service, returns, ids = [], [], [], []
    address = ("127.0.0.1", ports[0])
    traces = [[] for _ in range(count)]
    budgets = [None] * count
    begin, end = [None] * count, [None] * count
    started = [threading.Event() for _ in range(count)]
    release, held = threading.Event(), threading.Event()
    local, lock = threading.local(), threading.Lock()
    checks = {"addresses": True, "orderedLaunch": True, "expiredWhileHeld": True}

    def record(kind, event):
        i = getattr(local, "worker", None)
        if i is None:
            return
        stamp = time.monotonic_ns()
        with lock:
            traces[i].append(kind)
            if kind in ("find", "reply", "error"):
                checks["addresses"] &= event.connection_id == address
            else:
                checks["addresses"] &= event.address == address
            if kind == "start":
                arrivals.append(i)
                begin[i] = stamp
                started[i].set()
            elif kind == "out":
                end[i] = stamp
                ids.append(event.connection_id)
                service.append(i)
            elif kind == "in":
                ids.append(event.connection_id)
                returns.append(i)
            elif kind in ("timeout", "failed"):
                end[i] = stamp
                checks["expiredWhileHeld"] &= held.is_set() and not release.is_set()
            elif kind == "find":
                cmd = event.command
                if (cmd.get("find") != model.COLLECTION or cmd.get("filter") != {"_id": i}
                        or event.database_name != model.DB):
                    checks["addresses"] = False
                limit = cmd.get("maxTimeMS")
                budgets[i] = int(limit) if isinstance(limit, int) and not isinstance(limit, bool) else None
        if i == 0 and kind == "find":
            held.set()
            if not release.wait(6):
                checks["orderedLaunch"] = False

    class Events(monitoring.ConnectionPoolListener):
        def connection_check_out_started(self, event):
            record("start", event)

        def connection_checked_out(self, event):
            record("out", event)

        def connection_checked_in(self, event):
            record("in", event)

        def connection_check_out_failed(self, event):
            record("timeout" if event.reason == "timeout" else "failed", event)

        def pool_created(self, event):
            pass

        pool_closed = pool_ready = pool_cleared = pool_created
        connection_created = connection_closed = connection_ready = pool_created

    class Commands(monitoring.CommandListener):
        def started(self, event):
            record("find", event)

        def succeeded(self, event):
            record("reply", event)

        def failed(self, event):
            record("error", event)

    def worker(i, limit):
        local.worker = i
        try:
            with timeout(limit / 1000) if limit else nullcontext():
                if i and req["spentMS"]:
                    time.sleep(req["spentMS"] / 1000)
                found = coll.find_one({"_id": i})
                return "ok" if found == {"_id": i} else "other"
        except PyMongoError as exc:
            return "timeout" if exc.timeout else "other"
        finally:
            del local.worker

    with MongoClient(*address, directConnection=True, serverSelectionTimeoutMS=5000,
                     **req["options"], event_listeners=[Events(), Commands()]) as client:
        coll = client[model.DB][model.COLLECTION]
        coll.insert_many([{"_id": i} for i in range(count)])
        with ThreadPoolExecutor(max_workers=count) as pool:
            jobs = [pool.submit(worker, 0, None)]
            try:
                checks["orderedLaunch"] &= held.wait(2)
                for i, limit in enumerate(req["limits"], 1):
                    jobs.append(pool.submit(worker, i, limit))
                    checks["orderedLaunch"] &= started[i].wait(2)
                    if i < count - 1:
                        # Stagger application calls after observing each checkout-start event.
                        time.sleep(0.020)
                checkpoint = time.monotonic_ns()
                time.sleep(req["holdMS"] / 1000)
                held_us = (time.monotonic_ns() - checkpoint) // 1000
            finally:
                release.set()
            results = [job.result(timeout=8) for job in jobs]
    wait = [None if a is None or b is None else (b - a) // 1000 for a, b in zip(begin[1:], end[1:])]
    return {**checks, "arrivals": arrivals, "service": service, "returns": returns, "outcomes": results,
            "traces": traces, "budgets": budgets, "oneConnection": len(set(ids)) == 1,
            "heldUS": held_us, "waitUS": wait}


def validate(step, sample, compared):
    n = len(step.request["limits"]) + 1
    flags = {"oneConnection", "addresses", "orderedLaunch", "expiredWhileHeld"}
    order = {"arrivals", "service", "returns"}
    keys = flags | order | {"traces", "outcomes", "heldUS", "budgets", "waitUS"}
    if (type(sample) is not dict or set(sample) != keys or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not list for k in keys - flags - {"heldUS"})
            or any(type(i) is not int or not 0 <= i < n for k in order for i in sample[k])
            or any(len(sample[k]) != n for k in ("traces", "outcomes", "budgets")) or len(sample["waitUS"]) != n - 1
            or any(t not in ("timeout", "ok", "other") for t in sample["outcomes"])
            or any(type(t) is not list or any(e not in ("start", "out", "in", "timeout", "failed", "find",
                                                         "reply", "error") for e in t) for t in sample["traces"])
            or any(v is not None and (type(v) is not int or v < 0) for k in ("budgets", "waitUS") for v in sample[k])
            or type(sample["heldUS"]) is not int or sample["heldUS"] < 0):
        raise ValueError("invalid checkout observation")
    for i, events in enumerate(sample["traces"]):
        for sequence, key in (("arrivals", "start"), ("service", "out"), ("returns", "in")):
            if events.count(key) != sample[sequence].count(i):
                raise ValueError("checkout event count")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete checkout run")
    return result
