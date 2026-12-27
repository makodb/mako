"""Check the extra server witness against the same published case as the C program."""

import json
from base64 import b64decode
from functools import cache

from mongo80 import concern_errors, concern_files, fail_points, grid_retries, overload, overload_txn
from mongo80 import runner_watches, server_log_controls, server_watch, watch_programs, watch_resume
from mongo80 import pinning, server_commit, server_crud, server_discovery, server_implicit, server_recovery, server_routers
from mongo80 import retry_client_bulk, retry_writes, server_concern, server_faults as model, server_retries, server_writes
from mongo80.terms import FreshPassword


@cache
def retry_programs():
    plans = list(server_retries.histories())
    linked = {(p.suite + ".json", p.index): p for p in plans}
    if len(plans) != len(linked):
        raise ValueError("duplicate native retry program")
    return linked


def registered():
    import sources
    programs = [model.backpressure(row) for row in sources.rows("overload")]
    programs.extend(model.backpressure(row, transaction=True) for row in sources.rows("overload_txn"))
    programs.extend(retry_programs().values())
    for key in ("concern_errors", "concern_catalog", "concern_files"):
        programs.extend(server_concern.compile_program(row) for row in sources.rows(key))
    for key in ("retry_batches", "retry_client_bulk"):
        programs.extend(server_writes.compile_program(row) for row in sources.rows(key)
                        if row["suite"] in (*server_writes.BATCH, *retry_client_bulk.SUITES))
    programs.extend(server_writes.runner(index) for index in (3, 4, 5))
    for key in ("retry_writes", "retry_batches"):
        programs.extend(server_commit.compile_program(row) for row in sources.rows(key)
                        if row.get("fault", {}).get("configureFailPoint") == model.PRIMARY)
    programs.extend(server_watch.compile_program(row) for row in sources.rows("watch_resume"))
    programs.append(server_watch.compile_program(runner_watches.inputs(1), runner=True))
    programs.extend(server_crud.compile_program(*key) for key in server_crud.CASES)
    programs.extend(server_implicit.histories())
    programs.extend(server_log_controls.histories())
    table = {(p.suite + ".json", p.index): p for p in programs}
    if len(table) != len(programs) or len({p.name for p in programs}) != len(programs):
        raise ValueError("duplicate server fault witness")
    # published_runner_retries verifies equivalent operations and inputs.
    for index in range(3):
        table[server_writes.RUNNER + ".json", index] = table[retry_writes.PREFIX + server_commit.SAMPLE + ".json", index]
    table[server_implicit.MIRROR + ".json", 0] = table[server_implicit.ORIGINAL + ".json", 0]
    return table


def routers():
    import sources
    plans = [server_routers.compile_program(row) for key in ("pinning", "pin_statements")
             for row in sources.rows(key) if "fault" in row]
    table = {(p.suite + ".json", p.index): p for p in plans}
    if len(table) != len(plans) or len({p.name for p in plans}) != len(plans):
        raise ValueError("duplicate targeted program")
    # The C runner examples explicitly reuse the first two pin-auto inputs.
    # published_pin_statements checks their source equality before linking them.
    for index in (0, 1):
        table[server_routers.RUNNER + ".json", index] = table[server_routers.BODY + ".json", index]
    return table


def targeted(row):
    return row["suite"].removesuffix(".json") in (server_routers.BODY, server_routers.TERMINAL, server_routers.RUNNER)


def discovery():
    return {(p.suite + ".json", p.index): p for p in server_discovery.histories()}


def family(row):
    key = row["suite"].removesuffix(".json"), row["testIndex"]
    if key in server_discovery.CASES or key in server_recovery.CASES:
        return server_discovery
    return server_routers if targeted(row) else model


def operation(row):
    return "targetedFailPoint" if targeted(row) else "failPoint"


def member_example(row):
    return row["suite"] == server_writes.RUNNER + ".json" and row["testIndex"] < 3


def binding(row):
    ops = row["operations"]
    suite = row["suite"]
    audit = "faultPlacement"
    if suite.startswith(grid_retries.SUITE):
        audit = "interceptFind"
    elif suite.startswith(server_retries.TRANSACTIONS) and not suite.startswith(overload_txn.PREFIX):
        audit = "closeRequest"
    required = "replicaset"
    if suite == server_log_controls.SUITE + ".json":
        required = "single"
    if family(row) is server_discovery:
        key = suite.removesuffix(".json"), row["testIndex"]
        required = server_discovery.REQUIRED[server_discovery.profile(key)]
    if suite.startswith(concern_errors.PREFIX):
        audit, required = "injectConcern", "single"
    if suite.startswith(server_crud.PREFIX):
        name = suite.removeprefix(server_crud.PREFIX).removesuffix(".json")
        audit, required = server_crud.audit(name, row["testIndex"]), "single"
    if (suite.removesuffix(".json"), row["testIndex"]) in server_implicit.LOOKUPS:
        audit = "peerError"
    if suite.removesuffix(".json") in (server_implicit.ORIGINAL, server_implicit.MIRROR):
        audit = "writeConcernError"
    if suite.startswith(watch_programs.PREFIX) or suite == server_watch.RUNNER + ".json":
        audit = "getMoreFault"
    if targeted(row):
        audit, required = "targetedFault", "sharded"
    if member_example(row) or suite in {retry_writes.PREFIX + name + ".json" for name in retry_writes.SINGLE}:
        audit = "connectionLoss"
    op = operation(row)
    if (row.get("gate") != "candidate" or required not in row["ordinary"] or not row.get("history")
            or audit not in row.get("checked", []) or ops.count(op) != 1):
        raise ValueError("missing primary fault placement audit")
    return {"history": "native-" + row["history"],
            "path": f"/tests/{row['testIndex']}/operations/{ops.index(op)}"}


def log_probe(op, program):
    """Audit the published argument types before replacing opaque values."""
    command = server_log_controls.CASES[program.index]
    args = op["arguments"]
    body = dict(args["command"])
    if (args["commandName"] != command or next(iter(body)) != command
            or op["object"] != "database" or op["name"] != "runCommand"
            or op["expectError"] != {"isClientError": True}):
        raise ValueError("unexpected log control operation")
    if command == "authenticate":
        if not body["user"].startswith("CN="):
            raise ValueError("expected a subject name")
        body["user"] = "CN=contract"
    elif command in ("saslStart", "saslContinue"):
        if not b64decode(body["payload"], validate=True):
            raise ValueError("expected a nonempty encoded test marker")
        body["payload"] = "aW5lcnQ="
    else:
        if any(type(body[k]) is not str or not body[k] for k in (command, "pwd")):
            raise ValueError("missing user or password marker")
        body[command], body["pwd"] = "filter_probe", FreshPassword()
    probe = program.steps[2].request["command"]
    if list(body.items()) != list(probe.items()) or any(type(body[k]) is not type(probe[k]) for k in body):
        raise ValueError("published filter probe changed")


def describe(row, program, data=None):
    link = binding(row)
    standalone = row["suite"].startswith((concern_errors.PREFIX, server_crud.PREFIX, server_log_controls.SUITE))
    profile = fail_points.PROFILE if standalone else model.PROFILE
    suite = row["suite"].removesuffix(".json")
    if family(row) is server_discovery:
        profile = server_discovery.profile((suite, row["testIndex"]))
    if member_example(row):
        suite = retry_writes.PREFIX + server_commit.SAMPLE
    if suite == server_implicit.MIRROR:
        suite = server_implicit.ORIGINAL
    if targeted(row):
        profile = server_routers.PROFILE
        if suite == server_routers.RUNNER and row["testIndex"] in (0, 1):
            suite = server_routers.BODY
    op = operation(row)
    if (type(program) is not model.Native or program.profile != profile
            or (suite, row["testIndex"]) != (program.suite, program.index)
            or link["history"] != program.name or row["operations"].index(op) != program.position):
        raise ValueError("incorrect server fault case or operation")
    control = server_recovery.CONTROL if (suite, row["testIndex"]) in server_recovery.CASES else family(row).CONTROL
    install, disable = [s for s in program.steps if control in s.rules]
    if (install.request.get("clientSlot") != disable.request.get("clientSlot")
            or disable.request["command"] != model.disable(install.request["command"])):
        raise ValueError("server control must disable on the designated client")
    if data is not None:
        if suite == server_log_controls.SUITE:
            _, source_probe = data["tests"][program.index]["operations"]
            log_probe(source_probe, program)
        if suite.startswith(server_crud.PREFIX):
            database, options = server_crud.setup(suite.removeprefix(server_crud.PREFIX))
            client, = [e["client"] for e in data["createEntities"] if "client" in e]
            initial = [] if not database else [{"databaseName": database, "collectionName": "coll0",
                                                "documents": server_crud.SEED}]
            if (data.get("initialData", []) != initial or client["id"] != program.owner
                    or client.get("uriOptions", {}) != options):
                raise ValueError("published standalone CRUD setup changed")
        source = data["tests"][program.index]["operations"][program.position]
        entity = "session" if targeted(row) else "client"
        expected = {"name": op, "object": "testRunner",
                    "arguments": {entity: program.owner, "failPoint": install.request["command"]}}
        if json.dumps(source, sort_keys=True) != json.dumps(expected, sort_keys=True):
            raise ValueError("server control command differs from the published operation")
    return link


def extract(row, data):
    # Read the verified source bytes again here. Generated inventory may not yet exist.
    suite, index = row["suite"].removesuffix(".json"), row["testIndex"]
    if targeted(row) and "targetedFailPoint" in row["operations"]:
        import published_pinning
        import published_pin_statements
        vector = (published_pinning.inputs(data, pinning.UNPIN, index) if suite == server_routers.TERMINAL
                  else published_pin_statements.inputs(data, index))
        program = server_routers.compile_program(vector)
    elif family(row) is server_discovery:
        program = server_discovery.compile_program(suite, index)
    elif suite == server_log_controls.SUITE and index in server_log_controls.CASES:
        program = server_log_controls.compile_program(index)
    elif suite.startswith(server_crud.PREFIX) and (suite.removeprefix(server_crud.PREFIX), index) in server_crud.CASES:
        program = server_crud.compile_program(suite.removeprefix(server_crud.PREFIX), index)
    elif (suite, index) in server_implicit.LOOKUPS:
        program = server_implicit.read(server_implicit.LOOKUPS[suite, index])
    elif suite in (server_implicit.ORIGINAL, server_implicit.MIRROR) and index == 0:
        program = server_implicit.concern()
    elif suite.startswith(overload.PREFIX):
        from published_overload import inputs
        program = model.backpressure(inputs(data, suite.removeprefix(overload.PREFIX), index))
    elif suite.startswith(overload_txn.PREFIX):
        from published_overload_txn import inputs
        program = model.backpressure(inputs(data, suite.removeprefix(overload_txn.PREFIX), index), transaction=True)
    elif suite.startswith(concern_errors.PREFIX) and row["gate"] == "candidate":
        from published_concern_errors import file_inputs, inputs
        name = suite.removeprefix(concern_errors.PREFIX)
        reader = file_inputs if name in (concern_files.GRID, concern_files.MAP) else inputs
        program = server_concern.compile_program(reader(data, name, index))
    elif member_example(row):
        import published_runner_retries
        program = server_commit.compile_program(published_runner_retries.write_example(data, index))
    elif suite == server_writes.RUNNER and index in (3, 4, 5):
        program = server_writes.runner(index)
    elif (row["gate"] == "candidate" and suite.startswith(retry_writes.PREFIX)
          and suite.removeprefix(retry_writes.PREFIX) in server_commit.EXAMPLES):
        import published_retry_writes
        vector = published_retry_writes.inputs(data, suite.removeprefix(retry_writes.PREFIX), index)
        if "fault" not in vector:
            return
        program = server_commit.compile_program(vector)
    elif suite == server_watch.RUNNER and index == 1:
        program = server_watch.compile_program(runner_watches.inputs(1), runner=True)
    elif (suite.startswith(watch_programs.PREFIX)
          and index in watch_resume.INDEX.get(suite.removeprefix(watch_programs.PREFIX), ())):
        from published_watch_scope import inputs
        vector = inputs(data, suite.removeprefix(watch_programs.PREFIX), index, interrupt=True)
        program = server_watch.compile_program(vector)
    elif (row["gate"] == "candidate" and suite.startswith(retry_writes.PREFIX)
          and suite.removeprefix(retry_writes.PREFIX) in (*server_writes.BATCH, *retry_client_bulk.SUITES)):
        import published_retry_bulk
        import published_retry_writes
        name = suite.removeprefix(retry_writes.PREFIX)
        reader = published_retry_bulk if name in retry_client_bulk.SUITES else published_retry_writes
        program = server_writes.compile_program(reader.inputs(data, name, index))
    else:
        program = retry_programs().get((row["suite"], index))
        if program is None:
            return
    row["serverFault"] = describe(row, program, data)


def validate(row, program, deployed, peers):
    if program is None:
        if "serverFault" in row:
            raise ValueError("unregistered server fault witness")
        return
    if (row.get("serverFault") != describe(row, program) or deployed.get(program.name) != program.profile
            or program.name in peers):
        raise ValueError("missing or ambiguous server fault deployment")
