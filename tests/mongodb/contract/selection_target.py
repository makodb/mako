"""Published two-router selection test on an owned private sharded cluster."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import threading

from mongo80 import selection_prose as model
from mongo80.terms import Violation
import pool_target


class Saturation:
    def __init__(self, routers):
        self.ready = {address: set() for address in routers}
        self.changed = threading.Condition()

    def connection(self, name, event):
        with self.changed:
            if event.address not in self.ready:
                raise ValueError("unexpected router")
            pool = self.ready[event.address]
            if name == "connectionReadyEvent":
                pool.add(event.connection_id)
            elif name == "connectionClosedEvent":
                pool.discard(event.connection_id)
            elif name == "poolClearedEvent":
                pool.clear()
            self.changed.notify_all()

    def wait(self, limit):
        with self.changed:
            if not self.changed.wait_for(lambda: all(len(p) == limit for p in self.ready.values()), 30):
                raise Violation("both router pools must be full before starting selection")
            return [len(p) for p in self.ready.values()]


def distribution(routers, events, expected, req):
    counts = [0, 0]
    for address, database, command, name, predicate in events:
        if (address not in routers or database != req["database"] or command != "find"
                or name != req["collection"] or predicate != req["filter"]):
            raise Violation("unexpected command during router measurement")
        counts[routers.index(address)] += 1
    if sum(counts) != expected:
        raise Violation("expected one command-started event per findOne")
    return {"total": sum(counts), "first": counts[0], "second": counts[1]}


def observe(ports, req):
    from pymongo import MongoClient, monitoring
    if (type(ports) is not tuple or len(ports) != 2 or len(set(ports)) != 2
            or not all(type(port) is int and 0 < port < 65536 for port in ports)
            or req != model.program().steps[0].request):
        raise ValueError("unreviewed selection schedule")
    routers = tuple(("127.0.0.1", port) for port in ports)
    roster = Saturation(routers)
    started = []
    lock = threading.Lock()

    class Commands(monitoring.CommandListener):
        def started(self, event):
            with lock:
                started.append((event.connection_id, event.database_name, event.command_name,
                                event.command.get("find"), event.command.get("filter")))

        def succeeded(self, event):
            pass

        failed = succeeded

    def measure(count):
        workers = req["threads"]
        ready = threading.Barrier(workers, timeout=15)

        def find():
            ready.wait()
            for _ in range(count):
                collection.find_one(dict(req["filter"]))

        with lock:
            started.clear()
        with ThreadPoolExecutor(max_workers=workers) as executor:
            futures = [executor.submit(find) for _ in range(workers)]
            for future in futures:
                future.result()
        with lock:
            return distribution(routers, started, workers * count, req)

    options = {"serverSelectionTimeoutMS": 10000, "socketTimeoutMS": 10000}
    hosts = [f"{host}:{port}" for host, port in routers]
    with ExitStack() as stack:
        admin = stack.enter_context(MongoClient(*routers[0], directConnection=True, **options))
        control = pool_target.Control(admin, req)
        control.enable(True)
        try:
            listeners = [pool_target.listeners(roster)[0], Commands()]
            client = stack.enter_context(MongoClient(hosts, event_listeners=listeners, **req["options"], **options))
            collection = client[req["database"]][req["collection"]]
            full = roster.wait(req["options"]["maxPoolSize"])
            delayed = measure(req["delayed"])
        finally:
            control.enable(False)
        ordinary = measure(req["ordinary"])
        result = control.results
        entries = result["off"]["count"] - result["install"]["count"]
        return {**result, "ready": full, "delayed": delayed, "ordinary": ordinary,
                "matchedEntries": entries == delayed["first"]}


def measurement(plan, result):
    return {"history": plan.name, "ready": result["ready"],
            "entries": int(result["off"]["count"] - result["install"]["count"]),
            "delayed": result["delayed"], "ordinary": result["ordinary"]}


def summarize(records, observed):
    from mongo80.terms import check

    planned = [(name, step) for name, _, step in observed if model.RULE in step.rules]
    if type(records) is not list or len(records) != len(planned):
        raise ValueError("missing or extra router measurements")
    for row, (name, step) in zip(records, planned, strict=True):
        if (type(row) is not dict or set(row) != {"history", "ready", "entries", "delayed", "ordinary"}
                or row["history"] != name or type(row["entries"]) is not int
                or type(row["ready"]) is not list or any(type(n) is not int for n in row["ready"])):
            raise ValueError("invalid router selection record")
        for phase in ("delayed", "ordinary"):
            data = row[phase]
            if (type(data) is not dict or set(data) != {"first", "second", "total"}
                    or any(type(n) is not int for n in data.values()) or data["first"] + data["second"] != data["total"]):
                raise ValueError("invalid router selection totals")
        if row["entries"] <= 0 or row["entries"] != row["delayed"]["first"]:
            raise ValueError("wrong router delay count")
        try:
            for key in ("ready", "delayed", "ordinary"):
                check(step.expect[key], row[key], {})
        except Violation as error:
            raise ValueError("unverified router distribution") from error
    return records
