"""Run one closed catalog program with four names and a real private cursor."""

from mongo80 import catalog_deadlines as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer
import pool_target
import timeout_stream_target


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or node is None or not any(same_pattern(req, h.steps[0].request) for h in model.histories())):
        raise ValueError("unregistered catalog cursor deadline")
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", ports[0], directConnection=True, serverSelectionTimeoutMS=6000) as setup:
        db = setup[model.DB]
        if req["command"] == "listIndexes":
            for key in ("k", "j", "m"):
                db[model.COLL].create_index(key)
        else:
            for name in req["names"]:
                db.create_collection(name)
        if "install" not in req:
            return node_observer.execute(node, ports, req)
        gate = pool_target.Control(setup, req)
        gate.enable(True)
        try:
            result = node_observer.execute(node, ports, req)
        finally:
            gate.enable(False)
        return {**result, "faults": timeout_stream_target.entries(gate)}


def validate(step, sample, compared):
    required = {"commands", "maxTimeMS", "kills", "killed", "killFailures", "valid", "count", "result"}
    if "install" in step.request:
        required.add("faults")
    if type(sample) is not dict or not required <= set(sample) <= required | {"closeUS", "pauseUS", "live"}:
        raise ValueError("invalid catalog cursor fields")
    counts = {"kills", "killFailures", "count", "closeUS", "pauseUS", "faults"}
    if (sample["result"] not in ("ok", "timeout", "invalid", "other")
            or any(type(sample[k]) is not int or sample[k] < 0 for k in counts & set(sample))
            or any(type(sample[k]) is not bool for k in {"live", "valid", "killed"} & set(sample))
            or type(sample["commands"]) is not list or type(sample["maxTimeMS"]) is not list
            or len(sample["commands"]) != len(sample["maxTimeMS"])
            or any(c not in (step.command, "other", "getMore") for c in sample["commands"])
            or any(v is not None and (type(v) is not int or v < 0) for v in sample["maxTimeMS"])
            or sample["killFailures"] + int(sample["killed"]) > sample["kills"]):
        raise ValueError("invalid catalog deadline observation")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete catalog deadline run")
    return result
