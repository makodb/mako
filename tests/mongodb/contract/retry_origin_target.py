"""Use per-router fail points so each possible returned error has a distinct origin."""

from contextlib import ExitStack

from mongo80 import retry_origin as model
from mongo80.terms import same_pattern
import deadline_samples
import java_observer
import pool_target
import timeout_stream_target


def observe(ports, req, java):
    if (type(ports) is not tuple or len(ports) != 2 or len(set(ports)) != 2
            or any(type(port) is not int or not 0 < port < 65536 for port in ports)
            or not any(same_pattern(req, plan.steps[0].request) for plan in model.histories())):
        raise ValueError("unregistered router error sample")
    from pymongo import MongoClient
    gates = []
    with ExitStack() as clients, ExitStack() as cleanup:
        for port, point in zip(ports, req["points"], strict=True):
            admin = clients.enter_context(MongoClient("127.0.0.1", port, directConnection=True))
            gate = pool_target.Control(admin, {"install": point, "off": req["off"]})
            gate.enable(True)
            cleanup.callback(gate.enable, False)
            gates.append(gate)
        sample = java_observer.execute(java, ports[0], {**req, "second": ports[1]}, {}, origin=True)
    return {**sample, "faults": [timeout_stream_target.entries(gate) for gate in gates]}


def validate(step, sample, compared):
    lists = {"started", "failed", "codes", "faults"}
    if (compared or type(sample) is not dict or set(sample) != lists | {"result", "origin", "code", "refused"}
            or any(type(sample[k]) is not list or any(type(v) is not int for v in sample[k]) for k in lists)
            or type(sample["refused"]) is not bool or len(sample["faults"]) != 2
            or any(v < 0 for v in sample["faults"]) or len(sample["codes"]) != len(sample["failed"])
            or sample["result"] not in ("success", "driver", "server")
            or (type(sample["origin"]) is not int if sample["result"] == "server" else sample["origin"] is not None)
            or (sample["code"] is not None if sample["result"] == "success" else type(sample["code"]) is not int)):
        raise ValueError("invalid attempt origin")


def summarize(records, tasks, observed):
    result = deadline_samples.compare(records, tasks, observed, [], model.SUITE, validate)
    if len(records) != sum(getattr(p, "suite", None) == model.SUITE for p in tasks):
        raise ValueError("missing retry origin sample")
    return result
