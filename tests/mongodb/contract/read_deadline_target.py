"""Collect command budgets and faults for bound PyMongo enumeration schedules."""

import time

from mongo80 import read_deadlines as model
from mongo80.terms import same_pattern
import deadline_samples
import pool_target
import timeout_stream_target


def invoke(client, method):
    db = client[model.DB]
    if method == "databases":
        rows = [d for d in client.list_databases() if d["name"] == model.DB]
        return (len(rows) == 1 and rows[0]["empty"] is False and rows[0]["sizeOnDisk"] >= 0)
    if method == "names":
        return client.list_database_names().count(model.DB) == 1
    if method == "collections":
        return [d["name"] for d in db.list_collections()] == [model.COLL]
    if method == "indexes":
        return [d["name"] for d in db[model.COLL].list_indexes()] == ["_id_"]
    if method == "find":
        return db[model.COLL].find_one({"_id": 7}) == {"_id": 7}
    raise ValueError("unknown enumeration or read")


def retry_events(command):
    from pymongo import monitoring

    class Events(monitoring.CommandListener):
        def __init__(self):
            self.failures = []
            self.budgets = []
            self.requests = []

        def started(self, event):
            if event.command_name == command:
                cmd = dict(event.command)
                limit = cmd.pop("maxTimeMS", None)
                self.budgets.append(int(limit) if isinstance(limit, int) and not isinstance(limit, bool)
                                    else None if limit is None else -1)
                cmd.pop("$clusterTime", None)
                self.requests.append((event.database_name, cmd))

        def succeeded(self, event):
            pass

        def failed(self, event):
            if event.command_name == command:
                self.failures.append(event.failure.get("code"))

    return Events()


def observe(port, req):
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(req, h.steps[0].request) for h in model.histories())):
        raise ValueError("unregistered read budget")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    events = retry_events(req["command"])
    endpoint = {"directConnection": True, "serverSelectionTimeoutMS": 6000}
    with MongoClient("127.0.0.1", port, **endpoint) as admin:
        admin[model.DB][model.COLL].insert_one({"_id": 7})
        gate = pool_target.Control(admin, req)
        with MongoClient("127.0.0.1", port, **endpoint, **req["options"], event_listeners=[events]) as reader:
            reader.admin.command({"ping": 1})
            gate.enable(True)
            valid = False
            start = time.monotonic_ns()
            try:
                valid = invoke(reader, req["method"])
                result = "ok"
            except PyMongoError as exc:
                result = "retryable" if getattr(exc, "code", None) == 89 else "timeout" if exc.timeout else "other"
            finally:
                elapsed = (time.monotonic_ns() - start) // 1000
                gate.enable(False)
    database = "admin" if req["command"] == "listDatabases" else model.DB
    requests = events.requests
    equivalent = bool(requests and all(r == requests[0] and r[0] == database for r in requests))
    if requests and req["command"] == "listDatabases":
        equivalent &= requests[0][1].get("nameOnly", False) is (req["method"] == "names")
    sample = {"faults": timeout_stream_target.entries(gate), "elapsedUS": elapsed, "result": result,
              "attempts": len(requests), "errors": events.failures, "valid": valid, "equivalent": equivalent,
              "maxTimeMS": events.budgets}
    sample["budgetValid"] = within_budget(req, events.budgets)
    return sample


def within_budget(req, values):
    limit = req["options"].get("timeoutMS")
    if not limit:
        return bool(values) and all(v in (None, 0) for v in values)
    return (bool(values) and all(type(v) is int and 0 < v <= limit for v in values)
            and all(a - b >= 50 for a, b in zip(values, values[1:])))


def validate(step, sample, compared):
    keys = {"attempts", "errors", "maxTimeMS", "elapsedUS", "result", "valid", "equivalent", "faults", "budgetValid"}
    if (type(sample) is not dict or set(sample) != keys or sample["result"] not in ("ok", "retryable", "timeout", "other")
            or any(type(sample[k]) is not bool for k in ("valid", "equivalent"))
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("elapsedUS", "attempts", "faults"))
            or any(type(sample[k]) is not list or any(v is not None and type(v) is not int for v in sample[k])
                   for k in ("errors", "maxTimeMS"))
            or len(sample["errors"]) > sample["attempts"] or len(sample["maxTimeMS"]) != sample["attempts"]
            or sample["budgetValid"] is not within_budget(step.request, sample["maxTimeMS"])):
        raise ValueError("invalid read budget observation")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete read deadline run")
    return result
