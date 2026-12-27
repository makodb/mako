"""Type controls while a specific worker, index build or private member is live."""

from dataclasses import replace

from . import forced_stepdown, interrupt, lifecycle, live_quorum, replica, routing, voters
from .operator_trials import failure
from .option_pairs import monitored, rejection
from .terms import History, Number, ok, require


SUITE = "operation-option-types"
PREFIX = "operation_type_"
SCOPE = {"killOp": ("op",), "setIndexCommitQuorum": ("indexNames", "commitQuorum"),
         "replSetStepDown": ("force", "secondaryCatchUpPeriodSecs"), "shutdown": ("force", "timeoutSecs")}


def bad(control, path):
    require(path in SCOPE[control.command], "one supplied option")
    return rejection(routing.WIRE, control.request, path, "option.operation_type")


def cancel():
    plan = interrupt.interrupted()
    steps = list(plan.steps)
    i, = [i for i, step in enumerate(steps) if "interrupt.cancel" in step.rules]
    control, worker = steps[i:i+2]
    handle = control.request["op"]
    require(handle.name == interrupt.TOKEN and worker.start_before == 4, "only the tagged blocked insert")
    steps[i:i+2] = (bad(control, "op"), interrupt.snapshot(handle), control,
                    replace(worker, start_before=worker.start_before + 2))
    return replace(plan, name=PREFIX + "interrupt", steps=tuple(steps))


def quorum(conflict):
    plan = live_quorum.live(conflict)
    steps = list(plan.steps)
    control, = [s for s in steps if "quorum.change" in s.rules]
    waiting, = [s for s in steps if "quorum.unready" in s.rules]
    i = steps.index(control)
    worker = steps[i + 1]
    require(control.via == "primary" and worker.start_before and worker.command == "createIndexes",
            "the same two-index build remains open on the primary")
    extra = []
    for path in SCOPE[control.command]:
        invalid = bad(control, path)
        extra.extend((voters.MemberStep(invalid.rules, invalid.request, invalid.expect, invalid_type=path), waiting))
    subset = {**control.request, "indexNames": control.request["indexNames"][:1]}
    extra.extend((voters.MemberStep((*voters.WIRE, "quorum.partial"), subset, failure(None)), waiting))
    steps[i + 1] = replace(worker, start_before=worker.start_before + len(extra))
    steps[i:i] = extra
    return replace(plan, name=PREFIX + plan.name, steps=tuple(steps))


def shutdown():
    control = lifecycle.terminate(True)
    live = routing.admin("server.ping", {"ping": 1}, ok())
    steps = (live, bad(control, "force"), live, bad(control, "timeoutSecs"), live, control)
    return History(PREFIX + "shutdown", steps, lifecycle.PROFILE)


def stepdown(path):
    cmd = {"replSetStepDown": forced_stepdown.SECONDS, "secondaryCatchUpPeriodSecs": 0, "force": True}
    control = routing.admin("option.step_down", cmd, ok())
    primary = replace(forced_stepdown.status(True), rules=(*routing.WIRE, "option.member_state"))
    secondary = replace(forced_stepdown.status(False), rules=(*routing.WIRE, "option.member_state"))
    ping = routing.admin("server.ping", {"ping": 1}, ok())
    hello = routing.admin("option.member_hello", {"hello": 1},
                          ok(setName=replica.SET_NAME, isWritablePrimary=False, secondary=True))
    denied = routing.admin("topology.stepdown", {**cmd, "force": False}, failure(None))
    release = routing.admin("option.member_release", {"replSetFreeze": 0}, ok())
    steps = (primary, denied, primary, bad(control, path), primary, control, ping, hello, secondary, release)
    return History(PREFIX + "stepdown_" + path, steps, "replica")


def independent(plan, index):
    step = plan.steps[index - 1]
    # Even an early transition cannot change the typed control, the
    # expected secondary status or the final unfreeze on this member.
    if index in (5, 6) and plan.profile == "replica":
        return True
    if step.command != "replSetStepDown":
        return False
    fields = step.expect.fields
    return fields.get("success") is False or fields.get("ok") == Number(0)


def builds():
    return [quorum(False), quorum(True)]


def histories(*, driver):
    for path in SCOPE["replSetStepDown"]:
        plan = stepdown(path)
        yield monitored(plan, "client.step_option") if driver else plan
    if not driver:
        yield cancel()
        yield shutdown()
        yield from builds()
