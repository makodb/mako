"""Tailable cursor state and capped conversion around rejected requests."""

from dataclasses import replace

from .capped import Collection
from .catalog_option_pairs import inventory, metadata, step
from .histories import read_all
from .operator_trials import WIRE, failure
from .option_pairs import monitored, rejection
from .tail import Tail
from .terms import History, Step, ok, require


SUITE = "capped-option-types"


def cursor(label, space, field, *, member=False):
    tail = Tail(space)
    c = tail.store
    c.create()
    for key in (4, 1, 7):
        c.insert(key)
    tail.open({}, True)
    # Each continuation consumes one record or waits on an empty stream.
    tail.more(1, timeout=40, note="first")
    more = len(c.m.steps) - 1
    tail.more(1, timeout=40, note={"phase": "empty"})
    c.insert(2)
    tail.more(1, timeout=40, note="second")
    tail.close()
    steps = c.m.steps
    kill = len(steps) - 2
    steps[kill] = replace(steps[kill], request={**steps[kill].request, "comment": {"cleanup": True}},
                          rules=(*steps[kill].rules, "option.kill_comment"))
    good = steps[kill] if field == "cursors" else steps[more]
    if member:
        require(field == "cursors", "kill cursor array member")
        bad = Step((*WIRE, "option.kill_id"), {**good.request, "cursors": [1]}, failure(None))
    else:
        bad = rejection(WIRE, good.request, field, "option.cursor_type")
    # For a failed kill the first continuation must still return the
    # remaining row. A malformed getMore must not consume that row.
    steps.insert(more, bad)
    read_all(c.m)
    return replace(tail.finish(), name=label)


def transition(label, space, operation, path):
    c = Collection(space)
    for key in (3, 1, 2):
        c.insert(key)
    c.m.issue({"createIndexes": c.name, "indexes": [{"name": "by_v", "key": {"v": 1}}]})
    steps = c.m.steps
    index = len(steps)
    clone = operation == "cloneCollectionAsCapped"
    c.stats()
    read_all(c.m)
    c.m.issue({"listIndexes": c.name})
    if clone:
        steps.append(inventory(c.m.database, "snapshot", []))
    dest = c.copy("snapshot" if clone else None)
    control = steps[-1]
    require(control.command == operation, "capped control")
    if path in ("missing", "overflow"):
        require(not clone, "conversion error domain")
        invalid = dict(control.request)
        if path == "missing":
            del invalid["size"]
        else:
            # JavaScript number in the public release test.
            invalid["size"] = float(5308156746568725891247)
        bad = Step((*WIRE, "option.convert_size"), invalid, failure(72 if path == "missing" else 2))
    else:
        bad = rejection(WIRE, control.request, path, "option.capped_type")
    steps.insert(index, bad)
    if clone:
        c.insert(4)
        c.stats()
        read_all(c.m)
        c.m.issue({"listIndexes": c.name})
    dest.insert(5)
    dest.stats()
    read_all(dest.m)
    dest.m.issue({"listIndexes": dest.name})
    if clone:
        read_all(c.m)
    return replace(c.m.finish(), name=label)


def restrictions(label, space):
    db = "cap_limits_" + space
    # Check the logical collection options and absence of both destinations.
    options = {"timeseries": {"timeField": "time"}}
    ts = "series"
    buckets = "system.buckets." + ts
    records = [metadata(ts, options)]
    steps = [step(db, "create", {"create": ts, **options}, ok()), inventory(db, ts, records)]
    for source, destination, code in ((ts, "logical", 166), (buckets, "physical", 20)):
        cmd = {"cloneCollectionAsCapped": source, "toCollection": destination, "size": 1000, "$db": db}
        steps.append(Step((*WIRE, "option.capped_namespace"), cmd, failure(code)))
        steps.extend([inventory(db, destination, []), inventory(db, ts, records)])
    for source, code in ((ts, (166, 20)), ("missing", 26)):
        cmd = {"convertToCapped": source, "size": 1000, "$db": db}
        steps.append(Step((*WIRE, "option.capped_namespace"), cmd, failure(code)))
    steps.extend([inventory(db, ts, records), inventory(db, "missing", [])])
    return History(label, tuple(steps))


def independent(plan, index):
    name = plan.name.removeprefix("driver-")
    if name.endswith("_restrictions"):
        return index > 2
    if name.startswith(("capped_type_getMore_", "capped_type_killCursors_")):
        return index > 5  # First batch established the live cursor.
    return index > 4


def histories(*, driver):
    prefix = "capped_type_"
    space = "cap_c_" if driver else "cap_w_"
    rule = "client.capped_pair"
    for i, path in enumerate(("batchSize", "collection", "maxTimeMS", "cursors", "member")):
        kill = path in ("cursors", "member")
        label = prefix + ("killCursors_" if kill else "getMore_") + path
        plan = cursor(label, space + str(i), "cursors" if kill else path, member=path == "member")
        yield monitored(plan, rule) if driver else plan
    for op in ("cloneCollectionAsCapped", "convertToCapped"):
        paths = ("size", "writeConcern")
        paths += ("missing", "overflow") if op == "convertToCapped" else ("toCollection",)
        for path in paths:
            name = op + "_" + path
            plan = transition(prefix + name, space + name, op, path)
            yield monitored(plan, rule) if driver else plan
    plan = restrictions(prefix + "restrictions", space + "ts")
    yield monitored(plan, rule) if driver else plan
