"""Record retry events and verify final collection contents with a separate client."""

import time

from mongo80 import retry_budget as model
from mongo80.terms import same_pattern
import deadline_samples
import pool_target
import read_deadline_target
import timeout_stream_target


def budgets(req, values):
    if not read_deadline_target.within_budget(req, values):
        return False
    limit = req["options"].get("timeoutMS")
    if not limit:
        return True
    delay = req["install"]["data"]["blockTimeMS"]
    return values[0] >= limit - 150 and all(a - b >= delay - 15 for a, b in zip(values, values[1:]))


def exhausted(req, sample):
    errors = sample["errors"]
    return (sample["timedOut"] and req["options"].get("timeoutMS") == model.LIMIT
            and len(errors) == sample["attempts"] == sample["faults"] and len(errors) >= 2
            and errors[:-1] == [req["install"]["data"]["errorCode"]] * (len(errors) - 1)
            and errors[-1] in (None, 50, 6)
            and type(sample["maxTimeMS"][-1]) is int and 0 < sample["maxTimeMS"][-1] <= model.DELAY + 40)


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered retry deadline")
    from bson.int64 import Int64
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    write = req["command"] == "insert"
    initial = {"_id": 7, "state": "original"}
    addition = {"_id": 7 if req["duplicate"] else 8, "state": "added"}
    listener = read_deadline_target.retry_events(req["command"])
    endpoint = {"host": "127.0.0.1", "port": ports[0], "directConnection": True, "serverSelectionTimeoutMS": 6000}
    with MongoClient(**endpoint) as admin:
        coll = admin[model.DB][model.COLLECTION]
        coll.insert_one(initial)
        gate = pool_target.Control(admin, req)
        with MongoClient(**endpoint, **req["options"], event_listeners=[listener]) as client:
            client.admin.command({"ping": 1})
            test = client[model.DB][model.COLLECTION]
            gate.enable(True)
            timed_out = False
            start = time.monotonic_ns()
            try:
                if write:
                    reply = test.insert_one(addition)
                    correct = reply.acknowledged and reply.inserted_id == addition["_id"]
                else:
                    correct = test.find_one({"_id": 7}) == initial
                result = "ok" if correct else "other"
            except PyMongoError as exc:
                timed_out = exc.timeout
                result = "timeout" if timed_out else {6: "retryable", 2: "permanent", 11000: "duplicate"}.get(
                    getattr(exc, "code", None), "other")
            finally:
                elapsed = (time.monotonic_ns() - start) // 1000
                gate.enable(False)
        expected = [initial] + ([addition] if write and result == "ok" else [])
        correct_data = list(coll.find().sort("_id")) == expected
    requests = listener.requests
    same = bool(requests and all(r == requests[0] and r[0] == model.DB for r in requests))
    first = requests[0][1] if requests else {}
    retryable = write and req["options"]["retryWrites"]
    identity = (first.get(req["command"]) == model.COLLECTION and "lsid" in first and
                (type(first.get("txnNumber")) is Int64 if retryable else "txnNumber" not in first))
    sample = {"attempts": len(requests), "errors": listener.failures, "maxTimeMS": listener.budgets,
              "equivalent": same, "identity": identity, "correctData": correct_data, "timedOut": timed_out,
              "faults": timeout_stream_target.entries(gate), "elapsedUS": elapsed, "result": result}
    sample["budgetValid"] = budgets(req, sample["maxTimeMS"])
    sample["exhaustion"] = exhausted(req, sample)
    return sample


def validate(step, sample, compared):
    flags = {"timedOut", "equivalent", "identity", "correctData", "exhaustion", "budgetValid"}
    keys = {"result", "attempts", "faults", "elapsedUS", "errors", "maxTimeMS"} | flags
    if (type(sample) is not dict or set(sample) != keys or any(type(sample[k]) is not bool for k in flags)
            or sample["result"] not in ("ok", "retryable", "permanent", "duplicate", "other", "timeout")
            or sample["timedOut"] != (sample["result"] == "timeout")
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("attempts", "faults", "elapsedUS"))
            or any(type(sample[k]) is not list or any(v is not None and type(v) is not int for v in sample[k])
                   for k in ("errors", "maxTimeMS"))
            or len(sample["errors"]) > sample["attempts"] or len(sample["maxTimeMS"]) != sample["attempts"]
            or sample["exhaustion"] != exhausted(step.request, sample)
            or sample["budgetValid"] != budgets(step.request, sample["maxTimeMS"])):
        raise ValueError("invalid retry deadline sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete retry deadline run")
    return result
