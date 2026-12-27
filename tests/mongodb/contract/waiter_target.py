"""Withhold the first heartbeat or hold one checkout while the same number of workers queue."""

from concurrent.futures import ThreadPoolExecutor
import json
import logging
import threading
import time

from mongo80 import selection_waiters as model
from mongo80.terms import same_pattern
import deadline_samples


def phase(port, req, selection):
    from pymongo import MongoClient, monitoring
    from pymongo.errors import PyMongoError
    n = req["workers"]
    address = ("127.0.0.1", port)
    traces = [[] for _ in range(n)]
    arrivals = [threading.Event() for _ in range(n)]
    occupied, release, lost = threading.Event(), threading.Event(), threading.Event()
    local, lock = threading.local(), threading.Lock()
    connections, wrong = set(), threading.Event()

    def hold():
        occupied.set()
        if not release.wait(12):
            lost.set()

    def record(name):
        i = getattr(local, "index", None)
        if i is not None:
            with lock:
                traces[i].append(name)
                if name == ("waiting" if selection else "start"):
                    arrivals[i].set()

    class Logs(logging.Handler):
        def emit(self, log):
            kind = json.loads(log.getMessage()).get("message")
            if kind == "Waiting for suitable server to become available":
                record("waiting")
            elif kind == "Server selection succeeded":
                record("selected")
            elif kind == "Server selection failed":
                record("failed")

    class Discovery(monitoring.ServerHeartbeatListener):
        def started(self, event):
            if selection and not occupied.is_set():
                hold()

        def succeeded(self, event):
            pass

        failed = succeeded

    class Checkouts(monitoring.ConnectionPoolListener):
        def connection_check_out_started(self, event):
            record("start")

        def connection_checked_out(self, event):
            with lock:
                connections.add((event.address, event.connection_id))
            record("out")

        def connection_checked_in(self, event):
            record("in")

        def connection_check_out_failed(self, event):
            record("failed")

        def pool_created(self, event):
            pass

        pool_closed = pool_ready = pool_cleared = pool_created
        connection_created = connection_closed = connection_ready = pool_created

    class Queries(monitoring.CommandListener):
        def started(self, event):
            if event.command_name != "find":
                return
            i = getattr(local, "index", None)
            if (event.connection_id != address or event.database_name != req["database"]
                    or event.command["find"] != req["collection"] or event.command["filter"] != {"_id": i}):
                wrong.set()
            record("find")
            if not selection and i is None:
                hold()

        def succeeded(self, event):
            record("reply")

        def failed(self, event):
            record("error")

    def read(i):
        local.index = i
        try:
            return "ok" if coll.find_one({"_id": i}) is None else "unexpected"
        except PyMongoError:
            return "error"
        finally:
            del local.index

    logger, handler = logging.getLogger("pymongo.serverSelection"), Logs()
    previous = logger.level, logger.propagate
    logger.addHandler(handler)
    logger.propagate = False
    logger.setLevel(logging.DEBUG)
    try:
        with MongoClient(*address, directConnection=True, connect=True, **req["options"],
                         event_listeners=[Discovery(), Checkouts(), Queries()]) as client, \
                ThreadPoolExecutor(max_workers=n + 1) as pool:
            coll = client[req["database"]][req["collection"]]
            try:
                holder = None if selection else pool.submit(read, None)
                if not occupied.wait(4):
                    raise ValueError("failed to hold discovery or checkout")
                jobs = [pool.submit(read, i) for i in range(n)]
                until = time.monotonic() + 4
                for event in arrivals:
                    event.wait(max(0, until - time.monotonic()))
                time.sleep(req["holdMS"] / 1000)
                with lock:
                    blocked = [items.copy() for items in traces]
                held = not lost.is_set() and not any(job.done() for job in jobs)
            finally:
                release.set()
            outcomes = [job.result(timeout=10) for job in jobs]
            if holder and holder.result() != "ok":
                wrong.set()
    finally:
        logger.removeHandler(handler)
        logger.setLevel(previous[0])
        logger.propagate = previous[1]
        handler.close()
    return {"blocked": blocked, "traces": traces, "outcomes": outcomes, "stillHeld": held,
            "oneSocket": len(connections) == 1, "correctRequests": not wrong.is_set()}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered waiter comparison")
    return {name: phase(ports[0], req, name == "selection") for name in model.PHASES}


def validate(step, sample, compared):
    if type(sample) is not dict or set(sample) != set(model.PHASES):
        raise ValueError("missing waiter phase")
    n = step.request["workers"]
    flags = {"stillHeld", "oneSocket", "correctRequests"}
    lists = {"blocked", "traces", "outcomes"}
    for side in sample.values():
        if (type(side) is not dict or set(side) != flags | lists or any(type(side[k]) is not bool for k in flags)
                or any(type(side[k]) is not list or len(side[k]) != n for k in lists)
                or any(v not in ("ok", "error", "unexpected") for v in side["outcomes"])
                or any(type(row) is not list or any(v not in ("waiting", "failed", "error", *model.FIND) for v in row)
                       for row in side["blocked"] + side["traces"])
                or any(trace[:len(early)] != early for early, trace in zip(side["blocked"], side["traces"]))):
            raise ValueError("invalid waiter trace")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete waiter comparison")
    return result
