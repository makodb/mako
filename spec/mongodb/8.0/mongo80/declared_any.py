"""One literal of each BSON type for fields with no BSON type restriction."""

from dataclasses import replace

from . import bson_cases, bson_types, forwarded_options, request_metadata as shared
from .option_pairs import monitored
from .query_settings import Settings
from .terms import History


SUITE = "declaration-any"
PREFIX = "any_bson_"
FORWARDED = PREFIX + "member_"


def values():
    for row in bson_cases.typed():
        if "v" in row:
            yield bson_types.name(row["v"]), row["v"]


def comments(side):
    db = PREFIX + "comment_" + side
    cmd, rows = shared.reading(db)
    reads = [shared.wire(db, "declaration.any_comment", {**cmd, "comment": value}, rows)
             for _, value in values()]
    return History(db, (shared.seed(db), *reads, shared.wire(db, "find.read", cmd, rows)), "replica")


def markers():
    base = shared.replication("set", db=PREFIX + "replication")
    seed, status, read = base.steps
    reads = [replace(read, request={**read.request, "$replData": value},
                     rules=(*read.rules, "declaration.any_marker")) for _, value in values()]
    return replace(base, steps=(seed, status, *reads))


def member(command):
    db = FORWARDED + command
    base = forwarded_options.settings(command, db=db)
    seed, hello, read, *rest = base.steps
    cmd = read.request
    reads = [replace(read, request={**cmd, "querySettings": {**cmd["querySettings"], "comment": value}},
                     rules=(*read.rules, "declaration.any_member")) for _, value in values()]
    return replace(base, steps=(seed, hello, *reads, rest[-1]))


def catalog(side, tag, value):
    label = PREFIX + "setting_" + side + "_" + tag
    q = Settings(label)
    q.inventory()
    q.insert_settings(2, {"indexHints": [{"ns": q.namespace, "allowedIndexes": ["by_x"]}],
                          "queryFramework": "classic", "comment": value})
    step = q.m.steps[-1]
    q.m.steps[-1] = replace(step, rules=(*step.rules, "declaration.any_setting"))
    q.inventory(debug=True)
    q.read(3)
    q.remove(by_hash=False)
    q.inventory()
    return replace(q.finish(), name=label)


def members():
    for command in ("find", "aggregate", "distinct"):
        yield member(command)


def independent(plan, index):
    # The inventory after setQuerySettings consumes its returned hash.
    return index != 4 or not plan.name.removeprefix("driver-").startswith(PREFIX + "setting_")


def histories(*, driver):
    side = "c" if driver else "wire"
    for plan in (comments(side), *(catalog(side, tag, value) for tag, value in values())):
        yield monitored(plan, "client.any_comment") if driver else plan
    if not driver:
        yield markers()
        yield from members()
