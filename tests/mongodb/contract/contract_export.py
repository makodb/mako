"""Deterministic, one-way publication of symbolic histories before execution."""

from base64 import b64encode
from concurrent.futures import ProcessPoolExecutor
from dataclasses import fields, is_dataclass
from enum import Enum
from functools import cache
import hashlib
import json
import multiprocessing
from pathlib import Path
import re
import struct

import contract
import sources
from mongo80 import client_batches
from mongo80.terms import Long


FORMAT = "mongodb-8.0-history-v1"
NAME = re.compile(r"[A-Za-z0-9_.-]+")


def canonical(value):
    return json.dumps(value, allow_nan=False, ensure_ascii=True, separators=(",", ":"),
                      sort_keys=True).encode("ascii")


def line(data):
    return canonical(data) + b"\n"


@cache
def descriptor(cls):
    if not cls.__module__.startswith("mongo80.") or not is_dataclass(cls):
        raise ValueError(f"external term {cls.__name__}")
    return cls.__module__.split(".", 1)[1] + "." + cls.__qualname__, tuple(f.name for f in fields(cls))


def term(value):
    """Encode all model constructs without a generic object or string fallback."""
    t = type(value)
    if value is None or t in (str, bool):
        return value
    if t is int:
        return value if -(2**31) <= value < 2**31 else {"$integer": str(value)}
    if t is Long:
        return {"$long": str(value)}
    if t is float:
        return {"$doubleBits": struct.pack(">d", value).hex()}
    if t is bytes:
        return {"$bytes": b64encode(value).decode("ascii")}
    if t is dict:
        # Preserve field order, including the command verb and compound sort.
        return {"$fields": [[term(k), term(v)] for k, v in value.items()]}
    if t is list:
        return [term(v) for v in value]
    if t is tuple:
        return {"$tuple": [term(v) for v in value]}
    if t in (set, frozenset):
        return {"$" + t.__name__: sorted(map(term, value), key=canonical)}
    if isinstance(value, Enum) and t.__module__.startswith("mongo80."):
        return {"$enum": t.__module__.split(".", 1)[1] + "." + t.__qualname__ + "." + value.name}
    tag, names = descriptor(t)
    return {"$type": tag, **{name: term(getattr(value, name)) for name in names}}


def clause(rule):
    # Findings and endpoint-specific commentary never enter the exported contract.
    if "publishedAgainst" in rule:
        return {"status": "published", **{k: rule[k] for k in
                ("id", "layer", "commands", "obligation", "evidence", "publishedAgainst")}}
    status = "review" if "sourceReview" in rule else (
        "mandatoryReview" if "mandatoryReview" in rule else "mandatory")
    return {"status": status, **{k: rule[k] for k in ("id", "layer", "commands", "obligation", "evidence")}}


def publish(plan, rules, case=None, exchanges=()):
    names = {key for step in plan.steps for key in step.rules}
    names.update(step.review.rule for step in plan.steps if getattr(step, "review", None))
    data = {"format": FORMAT, "name": plan.name, "history": term(plan),
            "clauses": [clause(rules[k]) for k in sorted(names)]}
    if case is not None:
        data["driverPeer"] = {"input": term(case), "handshake": term(client_batches.greeting(case)),
                              "limits": term(case.hello()), "exchanges": term(exchanges)}
        if getattr(case, "parameters", None):
            data["driverPeer"]["sourceParameters"] = term(case.parameters)
        if hasattr(case, "reconnect"):
            data["driverPeer"]["reconnect"] = term(case.reconnect())
    return data


def models(name=None):
    plans = [*contract.compile_plans("all"), *contract.compile_plans("pool-events"),
             *contract.compile_plans("failpoints"), *contract.compile_plans("server-faults"),
             *contract.compile_plans("router-faults"), *contract.compile_plans("discovery-faults"),
             *contract.compile_plans("pool-faults"), *contract.compile_plans("driver-helpers"),
             *(p for suite in (*contract.PRIVATE_SUITES, *contract.OBSERVER_SUITES) for p in contract.compile_plans(suite))]
    for group in contract.local_cases().values():
        plans.extend(group)
    for plan in plans:
        if name is None or plan.name == name:
            yield None, plan, ()
    for model, _ in contract.DRIVER_SUITES.values():
        for case in model.CASES:
            if name is None or case.name == name:
                yield case, *case.compile()


def selected(name):
    matches = list(models(name))
    if len(matches) != 1:
        raise ValueError(f"expected one history named {name}")
    case, plan, exchanges = matches[0]
    return publish(plan, contract.rulebook(), case, exchanges)


@contract.defer_cycle_scans()
def hashes(compiled):
    rules = contract.rulebook()
    result = {}
    for case, plan, exchanges in compiled:
        if plan.name in result or not NAME.fullmatch(plan.name):
            raise ValueError(f"invalid or duplicate history name {plan.name}")
        if (case is None and exchanges) or (case is not None and case.name != plan.name):
            raise ValueError(f"wrong peer for {plan.name}")
        encoded = line(publish(plan, rules, case, exchanges))
        result[plan.name] = hashlib.sha256(encoded).hexdigest()
    if not result:
        raise ValueError("empty history selection")
    return result


def manifest(rows):
    return "".join(f"{rows[name]}  {name}\n" for name in sorted(rows))


def _full_manifest():
    return manifest(hashes(models())).encode("ascii")


@contract.defer_cycle_scans()
def _proposal(parallel):
    if not parallel:
        return _full_manifest(), contract.coverage(details=True)

    # Both traversals inherit the same validated plans. The child returns
    # bytes only. No model objects or coverage tables cross the pipe.
    contract.compile_plans("all")
    with ProcessPoolExecutor(max_workers=1, mp_context=multiprocessing.get_context("fork")) as pool:
        pending = pool.submit(_full_manifest)
        report = contract.coverage(details=True)
        return pending.result(), report


def bundle(destination, *, parallel=False):
    """Compile once, leaving the checked-in inputs and the live runner untouched."""
    output = Path(destination)
    if output.exists():
        raise ValueError("export bundle needs a new directory")
    before = contract.contract_id()
    runner = contract.harness_id()
    data, report = _proposal(parallel)
    report["specSHA256"] = contract.contract_id_with_manifest(data)
    markdown = "\n".join(contract.matrix.markdown(report)).rstrip() + "\n"
    if before != contract.contract_id() or runner != contract.harness_id():
        raise ValueError("source files changed during export")
    output.mkdir()
    (output / "histories.sha256").write_bytes(data)
    (output / "coverage.md").write_text(markdown, encoding="utf-8")


def parse(data):
    result = {}
    for line in data.splitlines():
        digest, _, name = line.partition("  ")
        if name in result or not NAME.fullmatch(name) or not re.fullmatch("[0-9a-f]{64}", digest):
            raise ValueError("invalid history digest or name")
        result[name] = digest
    if not result or manifest(result) != data:
        raise ValueError("expected a canonical history manifest")
    return result


def verify(compiled, *, complete=False):
    expected = parse((sources.SPEC / "histories.sha256").read_bytes().decode("ascii"))
    actual = hashes(compiled)
    changed = {k for k, v in actual.items() if expected.get(k) != v}
    if complete:
        changed.update(expected.keys() - actual.keys())
    if changed:
        raise ValueError(f"review changed histories before execution {sorted(changed)[:10]}")
    return actual
