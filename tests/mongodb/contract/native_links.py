"""Check the extra server witness against the same published case as the C program."""

import json
from functools import cache

from mongo80 import grid_retries, overload, overload_txn, server_faults as model, server_retries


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
    table = {(p.suite + ".json", p.index): p for p in programs}
    if len(table) != len(programs) or len({p.name for p in programs}) != len(programs):
        raise ValueError("duplicate server fault witness")
    return table


def binding(row):
    ops = row["operations"]
    suite = row["suite"]
    audit = "faultPlacement"
    if suite.startswith(grid_retries.SUITE):
        audit = "interceptFind"
    elif suite.startswith(server_retries.TRANSACTIONS) and not suite.startswith(overload_txn.PREFIX):
        audit = "closeRequest"
    if (row.get("gate") != "candidate" or "replicaset" not in row["ordinary"] or not row.get("history")
            or audit not in row.get("checked", []) or ops.count("failPoint") != 1):
        raise ValueError("missing primary fault placement audit")
    return {"history": "native-" + row["history"],
            "path": f"/tests/{row['testIndex']}/operations/{ops.index('failPoint')}"}


def describe(row, program, data=None):
    link = binding(row)
    if (type(program) is not model.Native or program.profile != model.PROFILE
            or (row["suite"], row["testIndex"]) != (program.suite + ".json", program.index)
            or link["history"] != program.name or row["operations"].index("failPoint") != program.position):
        raise ValueError("incorrect server fault case or operation")
    install, disable = [s for s in program.steps if model.CONTROL in s.rules]
    if (install.request.get("clientSlot") != disable.request.get("clientSlot")
            or disable.request["command"] != model.OFF):
        raise ValueError("server control must disable on the designated client")
    if data is not None:
        source = data["tests"][program.index]["operations"][program.position]
        expected = {"name": "failPoint", "object": "testRunner",
                    "arguments": {"client": program.owner, "failPoint": install.request["command"]}}
        if json.dumps(source, sort_keys=True) != json.dumps(expected, sort_keys=True):
            raise ValueError("server control command differs from the published operation")
    return link


def extract(row, data):
    # Read the verified source bytes again here. Generated inventory may not yet exist.
    suite, index = row["suite"].removesuffix(".json"), row["testIndex"]
    if suite.startswith(overload.PREFIX):
        from published_overload import inputs
        program = model.backpressure(inputs(data, suite.removeprefix(overload.PREFIX), index))
    elif suite.startswith(overload_txn.PREFIX):
        from published_overload_txn import inputs
        program = model.backpressure(inputs(data, suite.removeprefix(overload_txn.PREFIX), index), transaction=True)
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
    if (row.get("serverFault") != describe(row, program) or deployed.get(program.name) != model.PROFILE
            or program.name in peers):
        raise ValueError("missing or ambiguous server fault deployment")
