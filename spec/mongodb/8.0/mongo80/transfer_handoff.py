"""Two writers and two routers with an unavailable original route."""

from dataclasses import replace

from . import owners, replica, routed_txn, routing, stable_client, transfer_loss
from .client import ComparedCall
from .pin_faults import TRANSIENT, UNKNOWN
from .terms import Bind, Contains, DifferentFrom, Kind, Labels, Long, RecoveryResult, Ref, fail, ok, require


SUITE = "transfer-handoff"
READY = "owners.router_pair"
RECOVER = "client.transfer_handoff"
REPIN = "client.transfer_repin"
REPEAT = "client.handoff_repeat"
DECISION = "client.handoff_token"
DESTINATION = Ref("replacementRouter")
SCRIPTS = tuple(pair for pair in transfer_loss.SCRIPTS if pair[0] == "lose")


def bootstrap():
    base = owners.bootstrap()
    ready = (routing.hello(), owners.listing())
    both = tuple(replace(s, rules=(*s.rules, READY)) for s in ready)
    second = tuple(routed_txn.SecondRouter(**vars(s)) for s in both)
    return replace(base, name=replica.SETUPS[replica.SHARD_ROUTERS], profile=replica.SHARD_ROUTERS,
                   steps=(*base.steps, *both, *second))


def handoff(first):
    fields = first.expect.fields
    start, fail, retry, result = fields["routerEvents"]
    # The first attempt fails on the original router from the application's
    # perspective. Both callbacks for the retry must agree on a new server.
    new = Bind(DESTINATION.name, DifferentFrom(routed_txn.SERVER))
    retry = {**retry, "server": new}
    result = replace(result, fields={**result.fields, "server": DESTINATION})
    fields = {**fields, "routerEvents": [start, fail, retry, result],
              "commitRoutes": ["original", "replacement", "replacement"]}
    return replace(first, rules=(*first.rules, RECOVER), request={**first.request, "disableFirstRouter": True},
                   expect=replace(first.expect, fields=fields))


def explicit(step):
    start, result = step.expect.fields["routerEvents"]
    result = replace(result, fields={**result.fields, "server": DESTINATION})
    events = [{**start, "server": DESTINATION}, result]
    fields = {**step.expect.fields, "routerEvents": events}
    rules = tuple(RECOVER if rule == routed_txn.PIN else rule for rule in step.rules)
    return replace(step, rules=rules, expect=replace(step.expect, fields=fields))


def program(debit, actions):
    require(actions in SCRIPTS, "original commit reached the first router")
    base = transfer_loss.program(debit, actions, suffix="_switch", causal=True)
    steps = list(base.steps)
    initial, repeat = [i for i, s in enumerate(steps) if s.command == "commitTransaction"]
    steps[initial] = handoff(steps[initial])
    steps[repeat] = explicit(steps[repeat])
    for i in range(initial + 1, len(steps)):
        step = steps[i]
        if step.request["api"] == "mongoc_client_session_get_server_id":
            fields = step.expect.fields
            if fields["value"] == routed_txn.SERVER:
                fields = {**fields, "value": DESTINATION}
            steps[i] = replace(step, rules=(*step.rules, REPIN), expect=replace(step.expect, fields=fields))
    return replace(base, steps=tuple(steps), profile=replica.SHARD_ROUTERS)


def after_recovery(plan):
    first, repeat = [s for s in plan.steps if s.command == "commitTransaction"]
    if not first.expect.fields["success"]:
        return plan
    fields = repeat.expect.fields
    token = fields["events"][0]["command"].fields["recoveryToken"]
    require(token == first.expect.fields["reply"].fields["recoveryToken"], "latest delivered recovery token")
    start, end = fields["routerEvents"]
    failure = Contains({**fail(251).fields, "codeName": "NoSuchTransaction",
                        "errorLabels": Labels((TRANSIENT,), (UNKNOWN,))},
                       ("writeErrors", "writeConcernError", "recoveryToken"))
    failed = Contains({"phase": "failed", "commandName": "commitTransaction", "server": DESTINATION,
                       "requestId": end.fields["requestId"], "failure": failure}, ("recoveryToken",))
    rejected = Contains({"success": False, "events": fields["events"], "routerEvents": [start, failed],
                         "commitLabels": {TRANSIENT: True, UNKNOWN: False}, "reply": failure,
                         "error": Contains({"server": True, "code": 251, "message": Kind.NONEMPTY,
                                            "invalidState": False})})
    accepted = replace(repeat.expect, fields={**fields, "commitLabels": {TRANSIENT: False, UNKNOWN: False}})
    result = replace(repeat, request={**repeat.request, "inspectCommitLabels": True},
                     rules=(*repeat.rules, DECISION), expect=RecoveryResult(token, accepted, rejected))
    steps = list(plan.steps)
    steps[steps.index(repeat)] = ComparedCall.alongside(
        result, REPEAT, Contains({"success": True, "reply": ok()}, ("error",)))
    final = max(i for i, s in enumerate(steps) if REPIN in s.rules)
    owner = steps[final].expect
    unpinned = replace(owner, fields={**owner.fields, "value": Long(0)})
    steps[final] = replace(steps[final], expect=RecoveryResult(token, owner, unpinned))
    return replace(plan, steps=tuple(steps))


def histories():
    plans = stable_client.ordinary(program(first, actions) for first in (routing.SHARD, owners.SHARD)
                                   for actions in SCRIPTS)
    return [after_recovery(plan) for plan in plans]
