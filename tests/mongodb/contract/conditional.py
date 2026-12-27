"""Authored contracts for conditional cases without a matching runtime.

Keep this inventory independent of the runner's history and verdict tables.
A separately executable projection of the same semantics is never a pass
for the original automatic operation.
"""

from collections import Counter
import json

import published_classic
import published_classic_crud
import published_classic_predicates
import published_classic_providers
import published_classic_special
import published_classic_types
import published_kms
import published_kms_rotation
import published_qe_bulk
import published_qe_catalog
import published_qe_compact
import published_qe_crud
import published_qe_equality
import published_qe_fields
import published_qe_range
import published_qe_validator


def models(inputs, vault_inputs, root=None):
    yield from published_qe_range.cases(inputs, root)
    yield from published_qe_crud.cases(inputs, root)
    yield from published_qe_fields.cases(inputs, root)
    yield from published_qe_catalog.cases(root)
    yield from published_qe_validator.cases(inputs, root)
    yield from published_qe_equality.cases(inputs, root)
    yield from published_qe_bulk.cases(inputs, root)
    yield from published_qe_compact.cases(inputs, root)
    yield from published_kms.cases(inputs, root)
    yield from published_kms_rotation.cases(vault_inputs, root)
    yield from published_classic.cases(inputs, root)
    yield from published_classic_types.cases(inputs, root)
    yield from published_classic_predicates.cases(inputs, root)
    yield from published_classic_crud.cases(inputs, root)
    yield from published_classic_special.cases(inputs, root)
    yield from published_classic_providers.cases(inputs, root)


def key(row):
    return row["suite"], row["testIndex"]


def identical(x, y):
    return json.dumps(x, sort_keys=True) == json.dumps(y, sort_keys=True)


def operation_sites(item):
    for j, operation in enumerate(item["operations"]):
        path = f"/tests/{item['testIndex']}/operations/{j}"
        kind = "success"
        if "expectResult" in operation:
            kind = "result"
            path += "/expectResult"
        if "expectError" in operation:
            kind = "error"
            path += "/expectError"
        yield {"kind": kind, "path": path, "subject": operation["name"], "status": "gated"}
    for i, group in enumerate(item.get("expectEvents", [])):
        path = f"/tests/{item['testIndex']}/expectEvents/{i}"
        yield {"kind": "eventGroups", "path": path, "subject": group["client"], "channel": "command",
               "count": len(group["events"]), "ignoreExtra": group.get("ignoreExtraEvents", False),
               "status": "gated"}
        for j, event in enumerate(group["events"]):
            subject, = event
            yield {"kind": "events", "path": path + f"/events/{j}", "subject": subject, "channel": "command",
                   "status": "gated"}

    for i, group in enumerate(item.get("outcome", [])):
        yield {"kind": "outcome", "path": f"/tests/{item['testIndex']}/outcome/{i}",
               "subject": group["collectionName"], "database": group["databaseName"], "status": "gated"}


def validate_references(cases, programs):
    names = Counter(program.name for program in programs)
    for item in cases:
        for field in ("explicitHistory", "controlHistory"):
            if field in item and names[item[field]] != 1:
                raise ValueError(f"missing or ambiguous {field} for {key(item)}")


def summarize(programs, assertions, cases, inputs, vault_inputs):
    existing = {key(row): (row, entry) for row, entry in zip(programs, assertions, strict=True)
                if row["gate"] == "conditional" and "history" not in row}
    if not identical(cases, list(models(inputs, vault_inputs))):
        raise ValueError("conditional contracts disagree with the model")
    pending = set(existing)
    if len(pending) != sum(row["gate"] == "conditional" and "history" not in row for row in programs):
        raise ValueError("duplicate conditional source")
    kinds = Counter()
    explicit = Counter()
    control_cases = control_ops = 0
    for item in cases:
        location = key(item)
        if location not in pending:
            raise ValueError("conditional contract requires a unique gated source")
        pending.remove(location)
        row, entry = existing[location]
        if (key(entry) != location or row.get("ordinary") != [] or row.get("testRequirements") is not None
                or not identical(row["fileRequirements"], item["fileRequirements"])
                or row["operations"] != [op["name"] for op in item["operations"]]
                or not identical(entry["sites"], list(operation_sites(item)))):
            raise ValueError("changed conditional requirements or assertions")
        kinds.update(s["kind"] for s in entry["sites"])
        if "explicitHistory" in item:
            explicit[item["explicitCheck"]] += 1
        if "controlHistory" in item:
            operations = item["controlOperations"]
            if ("explicitHistory" in item or not operations or sorted(set(operations)) != operations
                    or any(type(i) is not int or not 0 <= i < len(item["operations"]) for i in operations)):
                raise ValueError("invalid server control selection")
            control_cases += 1
            control_ops += len(operations)
    if pending:
        raise ValueError(f"unmapped conditional case {min(pending)}")
    histories = {r["explicitHistory"] for r in cases if "explicitHistory" in r}
    controls = {r["controlHistory"] for r in cases if "controlHistory" in r}
    if histories & controls:
        raise ValueError("a server control cannot double as an encryption check")
    return {"cases": len(cases), "sites": sum(kinds.values()), "byKind": dict(sorted(kinds.items())),
            "explicitHistories": len(histories), "controlHistories": len(controls),
            "controlCases": control_cases, "controlOperations": control_ops,
            "explicit": dict(sorted(explicit.items())), "remaining": len(pending)}
