"""Server interruptions of a real change stream and its cached resume position."""

from dataclasses import replace

from . import fail_points, runner_watches, server_faults, stable_client, watch_programs, watch_resume
from .terms import Bind, Contains, Kind, Labels, Long, Number, Ref, fail, ok, require

RULE = "client.fault_watch"
CHECKOUT = "client.fault_checkout"
RUNNER = "unified/poc-change-streams"


def failure(code):
    require(code in watch_resume.CHECKOUT, "reviewed change stream error code")
    return Contains({"ok": Number(0), "code": Number(code, True), "errmsg": Kind.NONEMPTY,
                     "errorLabels": Labels((watch_resume.LABEL,))})


def preflight():
    """A lookup miss cannot enter a fault placed after checkout."""
    def probe(command, expected, lane=fail_points.WORKER):
        return fail_points.probe("checkout", command, expected, lane=lane)

    point = {fail_points.CONFIGURE: server_faults.CHECKOUT}
    data = {"errorCode": 6, "closeConnection": False}
    arm = {**point, "mode": {"times": 1}, "data": data, "$db": "admin"}
    off = {**point, "mode": "off", "$db": "admin"}
    name, db = "checkout_window", fail_points.DB
    more = {"collection": name, "$db": db}
    begin = {"aggregate": name, "pipeline": [{"$changeStream": {}}], "cursor": {}, "$db": db}
    cursor = Bind("checkoutCursor", Kind.LIVE_CURSOR)
    return (
        probe(arm, ok(count=Number(0, True)), fail_points.CONTROL),
        probe({"getMore": Long(7), **more}, fail(43)),
        probe(begin, ok(cursor=Contains({"id": cursor, "firstBatch": []}))),
        probe({"getMore": Ref(cursor.name), **more}, failure(6)),
        probe(off, ok(count=Number(1, True)), fail_points.CONTROL),
    )


def compile_program(row, *, runner=False):
    fault = row["fault"]
    checkout = fault["configureFailPoint"] == server_faults.CHECKOUT
    require(checkout or fault["configureFailPoint"] == fail_points.POINT and fault["data"]["failCommands"] == ["getMore"],
            "only independently modeled continuation controls")
    if runner:
        require(row == runner_watches.inputs(1), "runner two-loss case")
        suite = RUNNER
        plan, offsets = runner_watches.program(1)
    else:
        suite = watch_programs.PREFIX + row["suite"]
        plan, offsets = watch_resume.compile_program(row)
    plan, = stable_client.ordinary([plan])
    steps = list(plan.steps)
    start = offsets[0]
    end = next(i for i, s in enumerate(steps) if s.request["api"] == "mongoc_change_stream_destroy") + 1
    require(steps[start].command == "aggregate" and not steps[start].request.get("clientSlot")
            and any(s.request.get("clientSlot") == 1 and s.request["api"] == "mongoc_client_new"
                    for s in steps[:start]), "writer and observer before setup")
    target, = [i for i, s in enumerate(steps) if "watchFault" in s.request]
    evidence, = [i for i, s in enumerate(steps) if "watchApplied" in s.expect.fields]
    require(start < target <= evidence < end, "one fault interval inside the watch lifetime")
    request = dict(steps[target].request)
    actions = request.pop("watchFault")
    fields = dict(steps[evidence].expect.fields)
    observed = fields.pop("watchApplied")
    require(observed == (actions if type(actions) is list else [actions])
            and len(observed) == fault["mode"]["times"], "bounded continuation faults")
    if checkout:
        require(target == evidence and request["observeResume"] and fields["events"][0]["name"] == "getMore",
                "one getMore failure followed by a resume attempt")
        key = "checkoutRequestId"
        request["observeCheckout"] = True
        first, *rest = fields["events"]
        fields["events"] = [{**first, "requestId": Bind(key, Kind.INT64)}, *rest]
        fields["checkoutFailures"] = [{"requestId": Ref(key), "reply": failure(fault["data"]["errorCode"])}]
    steps[evidence] = replace(steps[evidence], expect=replace(steps[evidence].expect, fields=fields))
    rules = tuple(key for key in steps[target].rules if key != watch_resume.FAULT) + (CHECKOUT if checkout else RULE,)
    steps[target] = replace(steps[target], request=request, rules=rules)
    return server_faults.with_control(replace(plan, steps=tuple(steps)), suite, row["testIndex"], 0,
                                      fault, start, end, len(observed), shared=runner,
                                      owner="client0" if runner else "globalClient")
