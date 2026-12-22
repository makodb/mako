"""Two writers and two routers with an unavailable original route."""

from dataclasses import replace

from . import owners, replica, routed_txn, routing, stable_client, transfer_loss
from .terms import Bind, DifferentFrom, Ref, require


SUITE = "transfer-handoff"
READY = "owners.router_pair"
RECOVER = "client.transfer_handoff"
REPIN = "client.transfer_repin"
REPEAT = "client.handoff_repeat"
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
    if steps[initial].expect.fields["success"]:
        steps[repeat] = replace(steps[repeat], rules=(*steps[repeat].rules, REPEAT))
    for i in range(initial + 1, len(steps)):
        step = steps[i]
        if step.request["api"] == "mongoc_client_session_get_server_id":
            fields = step.expect.fields
            if fields["value"] == routed_txn.SERVER:
                fields = {**fields, "value": DESTINATION}
            steps[i] = replace(step, rules=(*step.rules, REPIN), expect=replace(step.expect, fields=fields))
    return replace(base, steps=tuple(steps), profile=replica.SHARD_ROUTERS)


def histories():
    return list(stable_client.ordinary(program(first, actions) for first in (routing.SHARD, owners.SHARD)
                                       for actions in SCRIPTS))
