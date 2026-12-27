"""Literal release command aliases with the canonical operation's state effects."""

from dataclasses import dataclass, replace

from . import migration_fields, owners, placement, range_cases, range_size, statistics
from .terms import Step, require

SUITE = "aliases"
NAMES = {"collstats": "collStats", "dbstats": "dbStats", "datasize": "dataSize",
         "findandmodify": "findAndModify", "deleteIndexes": "dropIndexes",
         "enablesharding": "enableSharding", "movechunk": "moveChunk",
         "moveprimary": "movePrimary", "removeshard": "removeShard",
         "shardcollection": "shardCollection"}


@dataclass(frozen=True)
class Alias(Step):
    @property
    def command(self):
        # The wire encoder always consumes the unmodified request below.
        return NAMES[next(iter(self.request))]


def use(plan, label, *names):
    selected = {NAMES[n]: n for n in names}
    steps, used = [], set()
    for step in plan.steps:
        if step.command in selected:
            require(type(step) is Step and not (step.review or step.on_member or step.flags or step.sequence
                    or step.reopen_before or step.preserve or step.start_before or step.invalid_type),
                    "plain alias step")
            literal = selected[step.command]
            body = {literal if k == step.command else k: v for k, v in step.request.items()}
            step = Alias((*step.rules, "alias." + literal.lower()), body, step.expect, pending=step.pending)
            used.add(literal)
        steps.append(step)
    require(used == set(names) and len(selected) == len(names), "one alias per selected command")
    return replace(plan, name="alias_" + label, steps=tuple(steps))


def local():
    measure = range_size.RangeSize("aliases")
    m = measure.model
    statistics.collection(m)
    statistics.database(m)
    measure.measure(estimate=False)
    m.issue({"createIndexes": m.collection, "indexes": [{"key": {"v": 1}, "name": "v1"}]})
    m.issue({"dropIndexes": m.collection, "index": "v1"})
    m.issue({"listIndexes": m.collection})
    m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "remove": True})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return use(m.finish(), "local", "collstats", "dbstats", "datasize", "deleteIndexes", "findandmodify")


def shard():
    p = placement.Placement("aliases")
    p.index()
    p.shard()
    p.insert((1, 4), (2, 8))
    return use(range_cases.finish(p), "shard", "shardcollection")


def remove():
    return use(owners.drain(), "remove", "removeshard")


def paired():
    yield use(owners.transfer(), "primary", "enablesharding", "moveprimary")
    yield use(migration_fields.transfer(True, True), "chunk", "movechunk")
    yield remove()


def histories():
    yield local()
    yield shard()
    yield from paired()
