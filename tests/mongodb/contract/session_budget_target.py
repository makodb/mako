"""Measure session budgets and transaction outcome with independent readback."""

from mongo80 import budget_sessions as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer


def consumed(limits):
    if limits and type(limits[0]) is int and type(limits[-1]) is int:
        return limits[0] - limits[-1]
    return None


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or node is None or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered session deadline")
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", ports[0], directConnection=True, serverSelectionTimeoutMS=6000) as setup:
        coll = setup[model.DB].create_collection(model.COLLECTION)
        sample = node_observer.execute(node, ports, req)
        rows = list(coll.find())
        value = "seen" if req["mode"] == "update" else "marker"
        sample["visible"] = True if rows == [{"_id": 42, "data": value}] else "other" if rows else False
        sample["consumedMS"] = consumed(sample["maxTimeMS"])
        sample["differenceMS"] = None if sample["consumedMS"] is None else abs(sample["consumedMS"])
        return sample


def validate(step, sample, compared):
    keys = {"events", "maxTimeMS", "result", "transaction", "session", "inserted", "ended", "callbacks",
            "visible", "consumedMS", "differenceMS"}
    optional = {"pausedUS", "isolated", "confirmed"} if step.request["mode"] in ("callback", "update") else set()
    if (type(sample) is not dict or not keys <= set(sample) <= keys | optional
            or type(sample["events"]) is not list or type(sample["maxTimeMS"]) is not list
            or len(sample["events"]) != len(sample["maxTimeMS"])
            or any(c not in ("insert", "find", "update", "commitTransaction", "abortTransaction", "outside", "other")
                   for c in sample["events"])
            or any(v is not None and (type(v) is not int or v < 0) for v in sample["maxTimeMS"])
            or sample["result"] not in ("ok", "validation", "timeout", "server", "other")
            or any(type(sample[k]) is not bool for k in ("session", "transaction", "ended", "inserted",
                                                        "isolated", "confirmed") if k in sample)
            or type(sample["visible"]) is not bool and sample["visible"] != "other"
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("callbacks", "pausedUS") if k in sample)
            or sample["consumedMS"] is not None and type(sample["consumedMS"]) is not int
            or sample["consumedMS"] != consumed(sample["maxTimeMS"])
            or sample["differenceMS"] is not None and type(sample["differenceMS"]) is not int
            or sample["differenceMS"] != (None if sample["consumedMS"] is None else abs(sample["consumedMS"]))):
        raise ValueError("invalid session deadline sample")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete session deadline run")
    return result
