"""Typed requests and wire envelopes for an unconfigured fail-point registry."""
from concurrent.futures import ThreadPoolExecutor
from itertools import product
from pathlib import Path
import time

from bson import BSON, Binary, Decimal128, Int64

from aggregation_replay import capture_commands, capture_wire, compare_pipeline
from retry_writes import send
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import exchange, frame

NAME = "waitForFailPoint"
READY = {NAME: "failCommand", "timesEntered": 0, "maxTimeMS": 10000}
UNKNOWN = {**READY, NAME: "noSuchPoint"}
CATALOG = Path(__file__).resolve().parents[2] / "crates/mako-mongodb/src/deployment_command/fail_points.txt"


def commands():
    values = [None, False, True, "none", {}, [], 0, -1, -0.5, 1, 3.5, Int64(2**32),
              Decimal128("0.75"), Decimal128("1.75"), Binary(b"a" * 16, 4)]
    for field, value in product([NAME, "timesEntered", "maxTimeMS"], enumerate(values)):
        i, item = value
        yield f"{field}-{i}", [], {**UNKNOWN, field: item}
    for i, target in enumerate(["", "noSuchPoint", "FailCommand", "failCommand", "no.such.point", "$test", "f\0p"]):
        yield f"name-{i}", [], {**READY, NAME: target}
    for i, target in enumerate([None, 1, "failCommand"]):
        for n, opts in enumerate([{}, {"timesEntered": 1}, {"maxTimeMS": 10000},
                                  {"timesEntered": "bad"}, {"maxTimeMS": "bad"}, {"help": True}]):
            yield f"missing-{i}-{n}", [], {NAME: target, **opts}
    for i, val in enumerate([-1, -2.5, 0, 0.4, Decimal128("0.4"), Decimal128("-2.9")]):
        yield f"already-{i}", [], {**READY, "timesEntered": val}
    options = [
        {}, {"other": True}, {"help": True}, {"help": 1}, {"help": False}, {"help": "true"},
        {"unknown": True, "help": True}, {"help": True, "maxTimeMS": -1},
        {"help": True, "timesEntered": "1"}, {"maxTimeMS": 0}, {"maxTimeMS": -1},
        {"maxTimeMS": "x"}, {"maxTimeMS": 10.1}, {"comment": {"value": True}},
        {"writeConcern": {"w": 1}}, {"writeConcern": {"w": "majority"}},
        {"writeConcern": {}}, {"writeConcern": 2}, {"writeConcern": {"w": -1}},
        {"readConcern": {}}, {"readConcern": 1}, {"readConcern": {"level": "local"}},
        {"readConcern": {"level": "majority"}}, {"readConcern": {"level": "snapshot"}},
        {"apiVersion": "1", "apiStrict": True}, {"apiVersion": "1", "apiDeprecationErrors": True},
        {"apiVersion": "2"}, {"$readPreference": {"mode": "secondaryPreferred"}},
    ]
    for database, (i, options) in product(["admin", "local", "shop"], enumerate(options)):
        yield f"{database}-{i}", [], {**READY, **options, "$db": database}


def wire_cases():
    command = {**READY, "$db": "admin"}
    for key in [NAME, "timesEntered", "maxTimeMS", "comment", "other", "help", "$db"]:
        initial = command.get(key, 1)
        for i, duplicate in enumerate([initial, None, False, 0, "x", {}]):
            pairs = list(command.items())
            if key not in command:
                pairs.append((key, initial))
            yield f"dup-{key}-{i}", frame(rawdoc(pairs + [(key, duplicate)]).raw)
    for name, before in product(["extra", NAME, "timesEntered", "maxTimeMS", "$db"], [True, False]):
        yield f"sequence-{name}-{before}", frame(BSON.encode(command), sequence=(name, [{}]), before=before)


def capture(address, client):
    return capture_commands(address, client, "admin", commands()) + capture_wire(address, wire_cases())


def fail_point_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
