"""Write concern errors observed in successful command callbacks on a private server."""

from dataclasses import replace

from . import concern_catalog, concern_errors, concern_files, server_faults, stable_client
from .terms import Contains, Number, ok, require


RULE = "client.fault_concern"
WITH_SETUP = ("createCollection", "rename", "dropIndex", "dropIndexes")


def delivered(original, issue):
    require(type(original) is Contains and "writeConcernError" in original.absent, "successful write receipt")
    return replace(original, fields={**original.fields, "writeConcernError": Contains(issue)},
                   absent=tuple(k for k in original.absent if k != "writeConcernError"))


def compile_program(row):
    suite = row["suite"]
    if suite in concern_errors.SUITES:
        model = concern_errors
    elif suite in (concern_catalog.COLLECTIONS, concern_catalog.INDEXES):
        model = concern_catalog
    else:
        model = concern_files
    plan, = stable_client.ordinary([model.compile_program(row)])
    steps = list(plan.steps)
    (index, call), = [(i, s) for i, s in enumerate(steps) if concern_errors.INJECT in s.rules]
    request, fields = dict(call.request), dict(call.expect.fields)
    issue = request.pop("injectConcern")
    skip = request.pop("concernEvent", 0)
    require(skip == row.get("skip", 0) and skip in (0, 1) and issue == row["concern"] == concern_errors.ERROR,
            "one designated write concern failure")
    require([event["name"] for event in fields["events"]] == [row["command"]] * (skip + 1),
            "all matching commands accounted for")
    mode = {"skip": 1} if skip else {"times": 1}
    fault = {"configureFailPoint": "failCommand", "mode": mode,
             "data": {"failCommands": [row["command"]], "writeConcernError": issue}}
    replies = []
    if skip:
        require(suite == concern_files.GRID and row["operation"] == "upload", "skip only the chunk write")
        replies.append({"name": "insert", "reply": ok(n=Number(1, True))})
    replies.append({"name": call.command, "reply": delivered(fields.pop("beforeConcern"), issue)})
    rules = tuple(k for k in call.rules if k != concern_errors.INJECT) + (RULE,)
    steps[index] = replace(call, rules=rules, request={**request, "observeServerReplies": True},
                           expect=replace(call.expect, fields={**fields, "serverReplies": replies}))
    start, end = index, index + 1
    if suite == concern_files.GRID:
        # The published operation can include a name lookup, upload stream or abort.
        start = max(i for i, s in enumerate(steps) if "client.grid_wc_setup" in s.rules) + 1
        end = next(i for i, s in enumerate(steps) if "client.grid_wc_files" in s.rules)
    elif suite == "bulkWrite":
        start, end = 0, len(steps) - 1
    require(start <= index < end and all(e["name"] != call.command for s in steps[start:index]
                                         for e in s.expect.fields["events"]), "installation precedes first match")
    prior = model is concern_catalog and row["operation"] in WITH_SETUP
    return server_faults.with_control(replace(plan, steps=tuple(steps)), concern_errors.PREFIX + suite,
                                      row["testIndex"], int(prior),
                                      fault, start, end, 1, shared=True, owner="client0")
