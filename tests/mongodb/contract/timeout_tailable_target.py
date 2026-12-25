"""Check public Node.js cursor APIs using a single owned target per case."""

from mongo80 import timeout_tailable as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer
import pool_target
import timeout_stream_target


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) not in (1, 2) or node is None
            or any(type(p) is not int or not 0 < p < 65536 for p in ports)
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unreviewed tailable cursor deadline")
    from pymongo import MongoClient

    opts = {**req["options"], "directConnection": len(ports) == 1, "serverSelectionTimeoutMS": 6000}
    with MongoClient("127.0.0.1", ports[0], event_listeners=[timeout_stream_target.listener(req)], **opts) as internal:
        db, coll = internal[req["database"]], req["collection"]
        db.drop_collection(coll)
        if "install" not in req:
            db.create_collection(coll, capped=True, size=1048576)
            return node_observer.execute(node, ports, req)
        if "create" in req:
            db.create_collection(coll, **req["create"])
        db[coll].insert_one(dict(req["document"]))
        control = pool_target.Control(internal, req)
        control.enable(True)
        try:
            sample = node_observer.execute(node, ports, req)
        finally:
            control.enable(False)
        return {**sample, "faults": timeout_stream_target.entries(control)}


def validate(step, sample, compared):
    keys = {"commands", "maxTimeMS", "nonzero", "first", "beforeMore", "result"}
    if "install" in step.request:
        keys.add("faults")
    if type(sample) is dict and sample.get("result") == "serverError":
        keys.add("code")
    if (type(sample) is not dict or set(sample) != keys
            or any(type(sample[k]) is not bool for k in ("first", "nonzero", "beforeMore"))
            or type(sample["commands"]) is not list
            or any(c not in ("find", "getMore", "other") for c in sample["commands"])
            or type(sample["maxTimeMS"]) is not list or any(type(m) is not bool for m in sample["maxTimeMS"])
            or len(sample["commands"]) != len(sample["maxTimeMS"])
            or sample["result"] not in ("invalid", "serverError", "timeout", "success", "other")
            or any(type(sample[k]) is not int or sample[k] < 0 for k in keys & {"code", "faults"})):
        raise ValueError("invalid tailable deadline sample")


def summarize(records, tasks, observed, published):
    return deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
