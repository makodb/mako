"""Bind public helper calls only to the specific published operations they exercise."""

from functools import cache
import json

from mongo80 import driver_helpers as helpers, server_faults
from mongo80.terms import check


@cache
def registered():
    programs = helpers.histories()
    registry = {(p.suite + ".json", p.index): p for p in programs}
    if len(registry) != len(programs) or len({p.name for p in programs}) != len(programs):
        raise ValueError("duplicate public helper program")
    return registry


def download(program, data):
    import published_grid_retries as reviewed
    from published_grid_ids import decode
    case, = [c for c in helpers.grid_cases() if (c.suite, c.index) == (program.suite, program.index)]
    primary, offset = case.compile()
    step, = program.steps
    req = step.request
    if data is not None:
        _, call, _, owner = reviewed.inputs(data, case, primary, primary.steps[offset])
        test = data["tests"][case.index]
        ops = test["operations"]
        if req["database"] != reviewed.DATABASE or owner != ("client0" if case.enabled else "client1"):
            raise ValueError("wrong download owner or database")
        if not case.enabled:
            entity = ops[0]["arguments"]["entities"][0]["client"]
            if entity["uriOptions"] != req["options"] or entity["id"] != owner:
                raise ValueError("changed disabled client")
        if case.count and json.dumps(ops[-2]["arguments"], sort_keys=True) != json.dumps(
                {"client": owner, "failPoint": req["install"]}, sort_keys=True):
            raise ValueError("unreviewed download control")
        seed = {s["collectionName"]: decode(s["documents"]) for s in data["initialData"]}
        check(seed, req["seed"], {})
        key = "filename" if case.named else "id"
        check(decode(call["arguments"]), {key: req[key]}, {})
        result = step.expect
        if result["result"] == "success":
            if call["expectResult"] != {"$$matchesHexBytes": result["bytes"].data.hex()}:
                raise ValueError("missing published download byte match")
        elif call["expectError"] != {"isError": True}:
            raise ValueError("missing published download failure")
        group, = test["expectEvents"]
        for published, pattern in zip(group["events"], result["events"], strict=True):
            check(pattern, decode(published["commandStartedEvent"]), {})
    paths = {}
    if not case.enabled:
        paths["/operations/0"] = ("success", "createEntities")
    if case.named:
        slot = int(not case.enabled) + int(bool(case.count))
        success = step.expect["result"] == "success"
        suffix, kind = ("expectResult", "result") if success else ("expectError", "error")
        paths[f"/operations/{slot}/{suffix}"] = (kind, "downloadByName")
    return primary.name, paths


def describe(row, program, data=None):
    primary, operations = download(program, data)
    if (row.get("history") != primary or row.get("gate") != "candidate" or not row.get("checked")
            or (row["suite"], row["testIndex"]) != (program.suite + ".json", program.index)
            or "replicaset" not in row["ordinary"]):
        raise ValueError("public helper missing its C operation or profile")
    paths = {f"/tests/{program.index}{path}": shape for path, shape in operations.items()}
    return {"history": program.name, "paths": list(paths)}, paths


def selected(row):
    program = registered().get((row["suite"], row["testIndex"]))
    if program is None:
        raise ValueError("unregistered public helper witness")
    link, paths = describe(row, program)
    if row.get("publicHelper") != link:
        raise ValueError("incorrect public helper witness")
    return paths


def validate(row, deployed, peers):
    program = registered().get((row.get("suite"), row.get("testIndex")))
    if program is None:
        if "publicHelper" in row:
            raise ValueError("unexpected public helper program")
        return
    selected(row)
    if (deployed.get(program.name) != program.profile or program.name in peers
            or program.profile not in ("replica", server_faults.PROFILE)):
        raise ValueError("invalid public helper deployment")
