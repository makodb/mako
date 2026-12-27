"""Freeze prerequisite-dependent contracts without scheduling or validating them as live runs."""

from hashlib import sha256

import contract
import contract_export
import matrix
import sources
from mongo80 import audit_enabled, retained_reshard
from mongo80.prerequisite import Observation
from mongo80.terms import Step

FORMAT = "mongodb-8.0-prerequisites-v1"
LOCK = sources.SPEC / "prerequisites.sha256"
WIRE = {"wire.frame", "wire.body"}


def programs():
    return (*audit_enabled.programs(), retained_reshard.history())


def validate(plans, reserved, normal):
    if reserved.keys() & normal.keys() or not reserved or not plans:
        raise ValueError("expected distinct prerequisite rules")
    names, used = set(), set()
    scope = set()
    for plan in plans:
        if (not contract_export.NAME.fullmatch(plan.name) or plan.name in names or not plan.prerequisite.strip()
                or not plan.steps or type(plan.steps[0]) is not Observation):
            raise ValueError("expected distinct prerequisite programs with explicit initial evidence")
        names.add(plan.name)
        for step in plan.steps:
            command = type(step) is Step
            if command:
                if (not WIRE.issubset(step.rules) or not step.request.get("$db")
                        or step.command.startswith("$") or matrix.outcome(step.expect) not in ("ok", "error")):
                    raise ValueError("expected observable public command")
            elif type(step) is not Observation or not step.source or step.source == "OP_MSG":
                raise ValueError("missing deployment observation")
            keys = set(step.rules) - (WIRE if command else set())
            if not keys or keys - reserved.keys() or len(step.rules) != len(set(step.rules)):
                raise ValueError("missing or unknown prerequisite rule")
            for key in keys:
                commands = reserved[key]["commands"]
                if (command and step.command not in commands) or (not command and commands):
                    raise ValueError(f"inapplicable prerequisite rule {key}")
                if command:
                    scope.add((key, step.command))
                used.add(key)
    if used != reserved.keys() or scope != {(key, c) for key, row in reserved.items() for c in row["commands"]}:
        raise ValueError("unreferenced prerequisite rule or command")


def export():
    plans = programs()
    reserved, normal = contract.rulebook(prerequisites=True), contract.rulebook()
    validate(plans, reserved, normal)
    clauses = {**reserved, **{k: normal[k] for k in WIRE}}
    return contract_export.line({
        "format": FORMAT,
        "scheduled": False,
        "clauses": [contract_export.clause(clauses[key]) for key in sorted(clauses)],
        "programs": [contract_export.term(p) for p in plans],
    })


def digest():
    return sha256(export()).hexdigest() + "  prerequisites.jsonl\n"


def verify():
    if digest().encode("ascii") != LOCK.read_bytes():
        raise ValueError("review changes to the prerequisite contracts")


def describe(entries):
    verify()
    plans = programs()
    operations = 0
    for p in plans:
        for idx, step in enumerate(p.steps, 1):
            if type(step) is not Step:
                continue
            operations += 1
            if step.command in entries:
                entries[step.command].setdefault("prerequisites", []).append({
                    "program": p.name, "step": idx, "requires": p.prerequisite, "scheduled": False,
                    "outcome": matrix.outcome(step.expect), "rules": list(step.rules)})
    return {"programs": {p.name: p.prerequisite for p in plans},
            "commands": operations, "observations": sum(len(p.steps) for p in plans) - operations,
            "rules": len(contract.rulebook(prerequisites=True)), "scheduled": False}
