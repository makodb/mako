"""Count PyMongo checkout failures and pool clears on one disposable local server."""

from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import threading
import time

from mongo80 import establishment_limits as model
from mongo80.terms import same_pattern
import deadline_samples


def observe(ports, plan, trust):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(plan, p) for p in model.histories())
            or (trust is not None) != plan.steps[0].request["tls"]):
        raise ValueError("unregistered connection rate case")
    from pymongo import MongoClient, monitoring
    from pymongo.errors import PyMongoError

    req = plan.steps[0].request
    endpoint = ("127.0.0.1", ports[0])
    options = {"tls": True, "tlsCAFile": str(trust)} if req["tls"] else {}
    counts, failures = Counter(), []
    lock = threading.Lock()
    workers = req["workers"]
    start = threading.Barrier(workers, timeout=12)
    field = model.SETTINGS[0][0]

    class Events(monitoring.ConnectionPoolListener):
        def note(self, name, event):
            with lock:
                counts[name] += 1
                if name == "failed":
                    failures.append(event.reason)
                counts["wrong"] += event.address != endpoint

        def connection_check_out_failed(self, event):
            self.note("failed", event)

        def pool_cleared(self, event):
            self.note("cleared", event)

        def connection_check_out_started(self, event):
            self.note("started", event)

        def connection_checked_out(self, event):
            self.note("checkedOut", event)

        def pool_created(self, event):
            pass

        pool_closed = pool_ready = connection_checked_in = pool_created
        connection_created = connection_closed = connection_ready = pool_created

    def read(_):
        start.wait()
        try:
            return coll.find_one(req["query"]) is not None
        except PyMongoError:
            return False

    with MongoClient(*endpoint, directConnection=True, serverSelectionTimeoutMS=5000, **options) as control, \
            MongoClient(*endpoint, directConnection=True, event_listeners=[Events()], **req["options"],
                        serverSelectionTimeoutMS=5000, **options) as client:
        # Reserve a separate connection for teardown before activating the rate limit.
        if control.admin.command({"getParameter": 1, field: 1})[field] is not False:
            raise ValueError("expected a fresh standalone")
        try:
            for command in req["configure"]:
                client.admin.command(command)
            state = control.admin.command({"getParameter": 1, **{k: 1 for k, _ in model.SETTINGS}})
            configured = all(state[k] == v for k, v in model.SETTINGS)
            coll = client[req["database"]][req["collection"]]
            seeded = coll.insert_one({}).acknowledged
            with ThreadPoolExecutor(max_workers=workers) as pool:
                finished = list(pool.map(read, range(workers)))
            with lock:
                totals, reasons = dict(counts), failures.copy()
        finally:
            time.sleep(1)
            control.admin.command(req["reset"])
        disabled = control.admin.command({"getParameter": 1, field: 1})[field] is False
    return {"tls": bool(options),
            "configured": configured, "seeded": seeded, "disabled": disabled,
            "workers": len(finished), "found": sum(finished), "endpoint": not totals.get("wrong"),
            "failures": reasons, **{k: totals.get(k, 0) for k in ("cleared", "started", "checkedOut")}}


def validate(step, sample, compared):
    flags = {"tls", "configured", "seeded", "disabled", "endpoint"}
    counts = {"workers", "found", "cleared", "started", "checkedOut"}
    if (type(sample) is not dict or set(sample) != flags | counts | {"failures"}
            or type(sample["failures"]) is not list
            or any(s not in ("connectionError", "timeout", "poolClosed") for s in sample["failures"])
            or any(type(sample[k]) is not bool for k in flags)
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts)
            or sample["found"] > min(sample["workers"], sample["checkedOut"])
            or sample["started"] != sample["checkedOut"] + len(sample["failures"])):
        raise ValueError("invalid rate limit observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete rate limit run")
    return result
