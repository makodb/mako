"""Bounded recipient oplog application during moves and unsharding."""

from dataclasses import replace

from . import collection_move, owners, redistribution, refinement, replica, routing
from .histories import read_all
from .model import Model
from .terms import History, Long, fail, require

SUITE = "applier-tasks"
OPTION = "oplogBatchApplierTaskCount"


def submit(plan, count):
    require(type(count) in (int, Long) and 1 <= count <= 256, "valid applier task count")
    steps = []
    for step in plan.steps:
        if step.command in ("moveCollection", "unshardCollection") and "applier.invalid" not in step.rules:
            body = dict(step.request)
            db = body.pop("$db")
            step = replace(step, request={**body, OPTION: count, "$db": db},
                           rules=(*step.rules, "applier.tasks"))
        steps.append(step)
    return replace(plan, name=plan.name + "_tasks", steps=tuple(steps))


def movement():
    return submit(collection_move.move(before_move=check_move), Long(1))


def invalid(command, namespace, to):
    body = {command: namespace, "toShard": to}
    for value in (Long(0), Long(257), "2"):
        yield routing.admin("applier.invalid", {**body, OPTION: value}, fail(14 if type(value) is str else 2))


def check_move(m, primary, recipient):
    ns = m.database + "." + m.collection
    for rejection in invalid("moveCollection", ns, recipient):
        m.steps.append(rejection)
        collection_move.inspect(m, primary)


def moving():
    db = "route_applier_move"
    primary, select = owners.assignment(db, routing.SHARD)
    m = Model("applier_move_limits", "items", db)
    m.steps.append(select)
    collection_move.mutation(m, {"insert": m.collection, "documents": owners.items("donor")})
    check_move(m, primary, owners.SHARD)
    return History(m.name, m.finish().steps, replica.SHARDS)


def check_unshard(p):
    for rejection in invalid("unshardCollection", p.ns, routing.SHARD):
        p.m.steps.append(rejection)
        p.distribution()
        read_all(p.m)


def unsharding():
    p = refinement.Refinement("applier_limits")
    check_unshard(p)
    return refinement.finish(p)


def histories():
    yield moving()
    yield unsharding()
    yield movement()
    yield submit(redistribution.unshard("upper", True, before_unshard=check_unshard), 256)
