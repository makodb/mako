"""Bind public helper calls only to the specific published operations they exercise."""

from dataclasses import replace
from functools import cache
import json

from mongo80 import causal_programs, concern_catalog, concern_files, driver_helpers as helpers
from mongo80 import fail_points, grid_ids, overload, pin_statements, server_faults, server_routers
from mongo80.terms import check


@cache
def registered():
    programs = helpers.histories()
    registry = {(p.suite + ".json", p.index): p for p in programs}
    if len(registry) != len(programs) or len({p.name for p in programs}) != len(programs):
        raise ValueError("duplicate public helper program")
    # The runner repeats one transaction. Audit both published assertions
    # independently and schedule the identical application call only once.
    alias = (server_routers.RUNNER + ".json", 0)
    if alias in registry:
        raise ValueError("duplicate interrupted insert alias")
    original = registry[server_routers.BODY + ".json", 0]
    registry[alias] = replace(original, suite=server_routers.RUNNER)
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


def rename(program, data):
    from published_grid_ids import decode
    step, = program.steps
    req = step.request
    case = grid_ids.CASES[program.index]
    if data is not None:
        test = data["tests"][program.index]
        check({s["collectionName"]: decode(s["documents"]) for s in data["initialData"]}, req["seed"], {})
        op = {"name": "rename", "object": "bucket0", "arguments": req["arguments"]}
        if case.missing:
            op["expectError"] = {"isError": True}
        check([op], decode(test["operations"]), {})
        for item in test["outcome"]:
            check(decode(item["documents"]), step.expect[item["collectionName"][3:]], {})
    paths = {"/operations/0/expectError": ("error", "rename")} if case.missing else {
        "/operations/0": ("success", "rename")}
    return case.compile().name, paths


def concern(program, data):
    import published_concern_errors as reviewed
    from published_grid_ids import decode
    step, = program.steps
    req = step.request
    catalog = program.index == 2
    suite = concern_catalog.INDEXES if catalog else concern_files.GRID
    args = req.get("arguments", {})
    if data is not None:
        ops = data["tests"][program.index]["operations"]
        vector = (reviewed.inputs if catalog else reviewed.file_inputs)(data, suite, program.index)
        if catalog:
            check(ops[0]["arguments"], req["index"], {})
        else:
            check({s["collectionName"]: decode(s["documents"]) for s in data["initialData"]}, req["seed"], {})
        check(decode(vector["arguments"]), args, {})
        check(ops[-2]["arguments"], {"client": "client0", "failPoint": req["install"]}, {})
        if (req["operation"] != vector["operation"] or step.command != vector["command"]
                or ops[-1]["expectError"] != {"errorCode": step.expect["result"]["writeConcern"]}):
            raise ValueError("changed public write concern helper")
    primary = "driver-ack_" + ("catalog_index_" if catalog else "files_") + str(program.index)
    return primary, {f"/operations/{2 if catalog else 1}/expectError": ("error", req["operation"])}


def causal(program, data):
    import published_causal as reviewed
    req = program.steps[0].request
    ops = [{"name": "find", "arguments": {"filter": req["filter"]}}, {"name": "dropIndexes", "arguments": {}}]
    if data is not None:
        test = data["tests"][program.index]
        check(reviewed.entities(data), req["documents"], {})
        check(list(reviewed.operations(test, "dropIndexes", False)), ops, {})
        check(data["createEntities"][0]["client"]["uriOptions"], req["options"], {})
        check(data["createEntities"][3]["session"]["sessionOptions"], req["session"], {})
        check(test["operations"][0]["expectResult"], program.steps[0].expect["rows"], {})
    vector = {"suite": program.suite, "testIndex": program.index, "collection": req["collection"],
              "namespace": req["database"] + "." + req["collection"], "documents": req["documents"],
              "operations": ops}
    return causal_programs.program(vector).name, {"/operations/1": ("success", "dropIndexes")}


def pressure(program, data):
    import published_overload as reviewed
    suite = program.suite.removeprefix(overload.PREFIX)
    vector, = [v for v in helpers.overload_cases() if (v["suite"], v["testIndex"]) == (suite, program.index)]
    primary = overload.compile_program(vector)
    operation = program.steps[0].expect["operation"]
    if data is not None:
        test = data["tests"][program.index]
        if json.dumps(reviewed.inputs(data, suite, program.index), sort_keys=True) != json.dumps(vector, sort_keys=True):
            raise ValueError("overload helper input changed")
        reviewed.audit(vector, primary, test)
        if operation["success"] == ("expectError" in test["operations"][-1]):
            raise ValueError("overload helper outcome changed")
        events = [{"command" + e["phase"].capitalize() + "Event": {"commandName": e["commandName"]}}
                  for e in operation["events"]]
        check([{"client": vector["client"], "events": events}], test["expectEvents"], {})
    suffix, kind = ("", "success") if operation["success"] else ("/expectError", "error")
    return primary.name, {"/operations/1" + suffix: (kind, vector["operation"])}


def interrupted(program, data):
    import published_pin_statements as reviewed
    row = helpers.interruption_input()
    primary, offsets = pin_statements.compile_program(row)
    step, = program.steps
    if data is not None:
        test = data["tests"][program.index]
        if reviewed.inputs(data, program.index) != row:
            raise ValueError("changed interrupted transaction inputs")
        reviewed.audit(primary, offsets, data["initialData"][0], test)
        ops = test["operations"]
        req, expect = step.request, step.expect
        source, = data["initialData"]
        if (source != {"databaseName": req["database"], "collectionName": req["collection"],
                       "documents": req["documents"]}
                or ops[2]["arguments"]["failPoint"] != req["install"]
                or req["inserts"] != [ops[i]["arguments"]["document"] for i in (1, 3)]
                or test["outcome"] != [{**source, "documents": expect["documents"]}]):
            raise ValueError("changed interrupted transaction setup or outcome")
        error = expect["exception"]
        if (ops[3]["expectError"] != {"errorCodeName": error["codeName"], "errorLabelsOmit": req["labels"]}
                or list(error["labels"].forbidden) != req["labels"]
                or error["code"] != row["fault"]["errorCode"]):
            raise ValueError("changed application error requirement")
    return primary.name, {"/operations/3/expectError": ("error", "insertOne")}


def reduction(program, data):
    from published_concern_errors import file_inputs
    vector = helpers.reduction_input()
    primary = concern_files.compile_program(vector)
    if data is not None:
        step, = program.steps
        req = step.request
        seed = {"databaseName": req["database"], "collectionName": req["collection"],
                "documents": req["documents"]}
        setup, call = data["tests"][program.index]["operations"]
        if (file_inputs(data, concern_files.MAP, program.index) != vector or data["initialData"] != [seed]
                or setup["arguments"]["failPoint"] != req["install"] or call["arguments"] != req["arguments"]
                or call["expectError"] != {"errorCode": step.expect["result"]["writeConcern"]}):
            raise ValueError("changed map-reduce command, inputs or error")
    return primary.name, {"/operations/1/expectError": ("error", "mapReduce")}


def describe(row, program, data=None):
    rule = program.steps[0].rules[0]
    reader = {helpers.DOWNLOAD: download, helpers.DISABLED: download, helpers.RENAME: rename,
              helpers.FILE_CONCERN: concern, helpers.DROP_CONCERN: concern, helpers.CAUSAL: causal,
              helpers.PRESSURE: pressure, helpers.INTERRUPTED: interrupted, helpers.MAP_CONCERN: reduction}[rule]
    primary, operations = reader(program, data)
    topology = ("sharded" if program.profile == server_routers.PROFILE else
                "single" if program.profile in ("standalone", fail_points.PROFILE) else "replicaset")
    if (row.get("history") != primary or row.get("gate") != "candidate" or not row.get("checked")
            or (row["suite"], row["testIndex"]) != (program.suite + ".json", program.index)
            or topology not in row["ordinary"]):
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
            or program.profile not in ("standalone", "replica", fail_points.PROFILE,
                                       server_faults.PROFILE, server_routers.PROFILE)):
        raise ValueError("invalid public helper deployment")
