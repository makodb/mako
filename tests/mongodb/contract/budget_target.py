"""Registered timeout inheritance with a dedicated server per invocation."""

from mongo80 import budget_options as model
from mongo80.terms import same_pattern
import deadline_samples
import node_observer
import pool_target
import timeout_stream_target


def observe(ports, req, node):
    if (type(ports) is not tuple or len(ports) != 1 or type(ports[0]) is not int or not 0 < ports[0] < 65536
            or node is None or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unregistered deadline options")
    from pymongo import MongoClient
    with MongoClient("127.0.0.1", ports[0], directConnection=True, serverSelectionTimeoutMS=6000) as setup:
        setup[model.DB][model.COLLECTION].insert_one({"_id": 7, "value": "seven"})
        if "pipeline" in req:
            sample = node_observer.execute(node, ports, req)
            db = setup[model.DB]
            if "saved" not in db.list_collection_names():
                sample["stored"] = False
            else:
                sample["stored"] = True if list(db.saved.find()) == [{"_id": 7, "value": "seven"}] else "other"
            return sample
        if "install" not in req:
            return node_observer.execute(node, ports, req)
        control = pool_target.Control(setup, req)
        control.enable(True)
        try:
            sample = node_observer.execute(node, ports, req)
        finally:
            control.enable(False)
        return {**sample, "faults": timeout_stream_target.entries(control)}


def validate(step, sample, compared):
    keys = {"commands", "maxTimeMS", "valid", "finite", "result", "timerOverflow"}
    if "pipeline" in step.request:
        keys.add("stored")
    if type(sample) is dict and sample.get("result") == "server":
        keys.add("code")
    if "install" in step.request:
        keys.add("faults")
    if (type(sample) is not dict or not keys <= set(sample) <= keys | {"elapsedUS"}
            or type(sample["commands"]) is not list or type(sample["maxTimeMS"]) is not list
            or len(sample["commands"]) != len(sample["maxTimeMS"])
            or any(c not in (step.command, "other") for c in sample["commands"])
            or any(v is not None and (type(v) is not int or v < 0) for v in sample["maxTimeMS"])
            or type(sample["timerOverflow"]) is not bool
            or any(type(sample[k]) is not int or sample[k] < 0 for k in ("faults", "elapsedUS") if k in sample)
            or type(sample["valid"]) is not bool or sample["result"] not in ("ok", "client", "timeout", "other", "server")
            or "code" in sample and type(sample["code"]) is not int
            or "stored" in sample and type(sample["stored"]) is not bool and sample["stored"] != "other"
            or sample["finite"] is not any(v is not None and v > 0 for v in sample["maxTimeMS"])):
        raise ValueError("invalid inherited deadline sample")


def summarize(records, tasks, observed, published):
    result = deadline_samples.compare(records, tasks, observed, published, model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("incomplete inherited deadline run")
    return result
