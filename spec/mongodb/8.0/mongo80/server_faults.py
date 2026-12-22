"""Run the published failure schedules with a private server control client."""

from dataclasses import dataclass, replace

from . import fail_points, overload, overload_txn, replica, stable_client
from .client import Call, ClientHistory
from .terms import Bind, Contains, Kind, Metric, Number, Ref, ok, require

SUITE = "server-faults"
PROFILE = "test-replica"
INIT = "test-replica-init"
CONTROL = "client.fault_control"
ACTOR = "client.fault_actor"
OVERLOAD = "client.fault_overload"
BASE = "failCommandEntries"
OFF = {fail_points.CONFIGURE: fail_points.POINT, "mode": "off"}
PRIMARY = "onPrimaryTransactionalWrite"
CHECKOUT = "failGetMoreAfterCursorCheckout"


def disable(command):
    name = command[fail_points.CONFIGURE]
    require(name in (fail_points.POINT, PRIMARY, CHECKOUT), "unsupported server control")
    return {fail_points.CONFIGURE: name, "mode": "off"}


@dataclass(frozen=True)
class Native(ClientHistory):
    suite: str = ""
    index: int = 0
    position: int = 0
    owner: str = ""


def bootstrap():
    from . import server_commit, server_watch
    history = replica.bootstrap()
    steps = history.steps + server_commit.preflight() + server_watch.preflight()
    return replace(history, name=INIT, profile=PROFILE, steps=steps)


def control(command, count, shared):
    request = {"api": "mongoc_client_command_simple", "database": "admin", "command": command,
               "failPointControl": True}
    if not shared:
        request["clientSlot"] = 1
    # The unified runner excludes control commands from its application event list.
    reply = Contains({"success": True, "events": [], "reply": ok(count=count)}, ("error",))
    return Call((CONTROL, ACTOR), fail_points.CONFIGURE, request, reply)


def actor():
    create = {"api": "mongoc_client_new", "clientSlot": 1, "defaultClient": True}
    return Call((ACTOR,), None, create, Contains({"events": [], "success": True}, ("error",)))


def with_control(plan, suite, index, position, command, start, end, count, *, shared, owner):
    require(0 <= start < end <= len(plan.steps) and count > 0, "bounded control interval")
    require(command.get("mode") != "off", "installation must enable a fault")
    off = disable(command)
    require(off == OFF or plan.profile == "replica", "specialized controls require a replica")
    steps = list(plan.steps)
    steps.insert(end, control(off, Metric(Ref(BASE, Kind.NONNEGATIVE), count), shared))
    steps.insert(start, control(command, Bind(BASE, Kind.NONNEGATIVE), shared))
    if not shared and not any(s.request.get("clientSlot") == 1 and s.request["api"] == "mongoc_client_new"
                              for s in plan.steps[:start]):
        steps.insert(0, actor())
    profile = {"replica": PROFILE, "standalone": fail_points.PROFILE}[plan.profile]
    return Native("native-" + plan.name, tuple(steps), profile, plan.retry_writes, plan.retry_reads,
                  suite, index, position, owner)


def server_errors(pattern, failure):
    """Keep error identities. Only the simulated reply fixes literal message text and ok width."""
    if type(pattern) is Contains:
        if pattern.fields == failure:
            return replace(pattern, fields={**failure, "ok": Number(0), "errmsg": Kind.NONEMPTY})
        return replace(pattern, fields=server_errors(pattern.fields, failure))
    if type(pattern) is dict:
        return {key: server_errors(value, failure) for key, value in pattern.items()}
    if type(pattern) is list:
        return [server_errors(item, failure) for item in pattern]
    return pattern


def backpressure(row, *, transaction=False):
    if transaction:
        plan, offsets = overload_txn.compile_program(row)
        owner = "client0"
        suite = overload_txn.PREFIX + row["suite"]
        position = 0 if row["suite"] in ("abort", "commit") else row["position"]
        start, end = offsets[position], offsets[-1] + 1
    else:
        plan = overload.compile_program(row)
        suite = overload.PREFIX + row["suite"]
        owner = {overload.LOOP: "internal_client", overload.MORE: "failPointClient"}.get(
            row["suite"], "fail_point_client")
        position = int("setup" in row)
    plan, = stable_client.ordinary([plan])
    target, = (i for i, s in enumerate(plan.steps) if "overloadFaults" in s.request)
    if not transaction:
        start = target
        end = len(plan.steps) if overload.WATCH in plan.steps[target].rules else target + 1
    require(start <= target < end, "fault must cover the target operation")
    call = plan.steps[target]
    request, fields = dict(call.request), dict(call.expect.fields)
    actions = request.pop("overloadFaults")
    require(actions == fields.pop("overloadApplied"), "one exact failure schedule")
    errors = [action["error"] for action in actions if action != "send"]
    require(errors and all(error == errors[0] for error in errors), "one published failure per attempt")
    events = [e.fields if type(e) is Contains else e for e in fields["attemptEvents"]]
    require(len(errors) == sum(event["phase"] == "failed" for event in events),
            "fault count agrees with the required callbacks")
    steps = list(plan.steps)
    steps[target] = replace(call, rules=(*call.rules, OVERLOAD), request=request,
                            expect=replace(call.expect, fields=fields))
    for i in range(target, end):
        steps[i] = replace(steps[i], expect=server_errors(steps[i].expect, errors[0]))
    return with_control(replace(plan, steps=tuple(steps)), suite, row["testIndex"], position,
                        row["fault"], start, end, len(errors), shared=transaction, owner=owner)
