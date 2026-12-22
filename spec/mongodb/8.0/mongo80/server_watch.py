"""Server interruptions of a real change stream and its cached resume position."""

from dataclasses import replace

from . import fail_points, runner_watches, server_faults, stable_client, watch_programs, watch_resume
from .terms import require

RULE = "client.fault_watch"
RUNNER = "unified/poc-change-streams"


def compile_program(row, *, runner=False):
    fault = row["fault"]
    require(fault["configureFailPoint"] == fail_points.POINT and fault["data"]["failCommands"] == ["getMore"],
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
    steps[evidence] = replace(steps[evidence], expect=replace(steps[evidence].expect, fields=fields))
    rules = tuple(key for key in steps[target].rules if key != watch_resume.FAULT) + (RULE,)
    steps[target] = replace(steps[target], request=request, rules=rules)
    return server_faults.with_control(replace(plan, steps=tuple(steps)), suite, row["testIndex"], 0,
                                      fault, start, end, len(observed), shared=runner,
                                      owner="client0" if runner else "globalClient")
