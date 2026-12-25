"""Apply CSOT prose 9 and 10 to fresh public clients on owned deployments."""

import time
from contextlib import nullcontext

from mongo80 import timeout_transactions as model
from mongo80.terms import Violation, same_pattern
import deadline_samples
import pool_target


def listener():
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.events = []

        def record(self, event, status):
            if event.command_name in ("insert", "abortTransaction"):
                self.events.append(event.command_name + "." + status)

        def started(self, event):
            self.record(event, "started")

        def failed(self, event):
            self.record(event, "failed")

        def succeeded(self, event):
            self.record(event, "succeeded")

    return Commands()


def exercise(client, req, events):
    import pymongo
    from pymongo.errors import PyMongoError

    coll = client[req["database"]][req["collection"]]
    callback = req["mode"] == "callback"
    session = client.start_session()
    try:
        def insert(current):
            coll.insert_one(dict(req["document"]), session=current)

        if not callback:
            session.start_transaction()
            insert(session)
            if events.events != ["insert.started", "insert.succeeded"]:
                raise Violation("missing successful transaction setup")
            events.events.clear()
        scope = pymongo.timeout(req["timeoutMS"] / 1000) if req["mode"] == "operation" else nullcontext()
        result = "success"
        start = time.monotonic_ns()
        try:
            with scope:
                if callback:
                    session.with_transaction(insert)
                else:
                    session.end_session()
        except PyMongoError as error:
            result = "timeout" if error.timeout else "other"
        elapsed = (time.monotonic_ns() - start + 999) // 1000
        data = {"result": result, "elapsedUS": elapsed, "events": list(events.events)}
        if not callback:
            data["abortStarted"] = model.STARTED in data["events"]
        return data
    finally:
        if not session.has_ended:
            session.end_session()


def observe(ports, req, node=None):
    if (type(ports) is not tuple or len(ports) not in (1, 2)
            or any(type(p) is not int or not 0 < p < 65536 for p in ports)
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unreviewed transaction timeout schedule")
    from pymongo import MongoClient

    # Target only the mongos where the control is installed.
    options = {**req["options"], "directConnection": len(ports) == 1, "serverSelectionTimeoutMS": 6000}
    if req["mode"] != "operation":
        limits = {"timeoutMS": req["timeoutMS"]}
    else:
        limits = {}
    events = listener()
    with MongoClient("127.0.0.1", ports[0], event_listeners=[listener()], **options) as internal:
        internal[req["database"]].drop_collection(req["collection"])
        control = pool_target.Control(internal, req)
        control.enable(True)
        try:
            if req.get("observer") == "node":
                import node_observer
                sample = node_observer.execute(node, ports, req)
            else:
                with MongoClient("127.0.0.1", ports[0], event_listeners=[events], **limits, **options) as client:
                    sample = exercise(client, req, events)
        finally:
            control.enable(False)
        before, after = control.results["install"], control.results["off"]
        return {"enabled": before.get("ok") == 1, "disabled": after.get("ok") == 1,
                "faults": int(after["count"]) - int(before["count"]), **sample}


def validate(step, sample, compared):
    names = {"insert", "abortTransaction"}
    events = {c + "." + s for c in names for s in ("started", "failed", "succeeded")}
    keys = {"enabled", "disabled", "faults", "events", "result", "elapsedUS"}
    if compared:
        keys.add("abortStarted")
    if (type(sample) is not dict or set(sample) != keys
            or any(type(sample[k]) is not bool for k in ("enabled", "disabled"))
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("elapsedUS", "faults"))
            or sample["result"] not in ("success", "timeout", "other")
            or type(sample["events"]) is not list or any(e not in events for e in sample["events"])
            or compared and sample["abortStarted"] is not (model.STARTED in sample["events"])):
        raise ValueError("invalid transaction deadline sample")


def summarize(records, tasks, observed, published):
    return deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
