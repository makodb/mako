"""Run isolated connection deadline checks with disposable reference accounts."""

import time
import threading

import auth_target
import pool_target
from mongo80 import timeout_auth as model
from mongo80.terms import Violation, same_pattern


class Population:
    def __init__(self):
        self.changed = threading.Condition()
        self.created = set()
        self.matches = set()

    def connection(self, name, event):
        with self.changed:
            if name == model.CREATED:
                self.created.add(event.connection_id)
            elif name in (model.READY, model.CLOSED) and event.connection_id in self.created:
                self.matches.add(name)
            self.changed.notify_all()

    def wait(self, req):
        with self.changed:
            if self.changed.wait_for(lambda: req["event"] in self.matches, timeout=req["waitMS"] / 1000):
                return [model.CREATED, req["event"]]
            return [model.CREATED] if self.created else []


def exercise(settings, req):
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    from timeout_target import listener
    population = Population()
    callbacks = [pool_target.listeners(population)[0], listener()]
    with MongoClient(**settings, event_listeners=callbacks) as client:
        if "waitMS" in req:
            # Observe the requested event before close can produce its own notifications.
            return {"events": population.wait(req)}
        collection = client[req["database"]][req["collection"]]
        timed_out = False
        start = time.monotonic_ns()
        try:
            collection.insert_one(dict(req["document"]))
        except PyMongoError as error:
            timed_out = error.timeout
        return {"elapsedUS": (time.monotonic_ns() - start + 999) // 1000, "timeout": timed_out}


def observe(port, trust, plan):
    if (type(port) is not int or not 0 < port < 65536 or not trust
            or not any(same_pattern(plan, p) for p in model.histories())):
        raise ValueError("unreviewed authenticated timeout schedule")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    from timeout_target import listener

    req = plan.steps[0].request
    settings = {**auth_target.settings(port, trust, single=True), **req["defaults"]}
    try:
        auth_target.account(settings)
        with MongoClient(**settings, event_listeners=[listener()]) as admin:
            enabled = admin.admin.command(dict(req["control"]))
            try:
                observed = exercise({**settings, **req["options"]}, req)
            finally:
                disabled = admin.admin.command(dict(req["off"]))
        return {"enabled": enabled.get("ok") == 1, "disabled": disabled.get("ok") == 1,
                "faults": int(disabled["count"]) - int(enabled["count"]), **observed}
    except PyMongoError:
        raise Violation("private authenticated timeout setup failed") from None


def measurement(plan, result):
    """Allow only fixed event names, booleans and counters into the report."""
    def natural(n):
        return type(n) is int and n >= 0

    expected = plan.steps[0].expect
    if (type(result) is not dict or set(result) != set(expected)
            or type(result["enabled"]) is not bool or type(result["disabled"]) is not bool
            or not natural(result["faults"])):
        raise ValueError("unexpected private deadline result")
    if "timeout" in result:
        if type(result["timeout"]) is not bool or not natural(result["elapsedUS"]):
            raise ValueError("invalid private deadline sample")
    elif result["events"] not in ([], [model.CREATED], expected["events"]):
        raise ValueError("unexpected pool event sequence")
    return {"history": plan.name, "sample": result}


def summarize(records, tasks, observed):
    from mongo80.terms import check

    plans = {p.name: p for p in tasks if getattr(p, "suite", None) == model.SUITE}
    passed = {name for name, _, _ in observed if name in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected handshake deadline observation")
        name = row["history"]
        seen.add(name)
        measurement(plans[name], row["sample"])
        try:
            check(plans[name].steps[0].expect, row["sample"], {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("handshake deadline observation disagrees with verdict")
    if passed - seen:
        raise ValueError("missing handshake deadline observation")
    return records
