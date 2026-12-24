"""Typed dates and timestamps, repeated reads, and absence of empty writes from the oplog."""

from dataclasses import replace

from .atomic_client import AtomicClient
from .histories import read_all
from .model import Model
from .terms import Bind, Contains, Kind, Long, Millis, Ref, Step, WallFloor, ok, require


EMPTY = ("$addToSet", "$bit", "$currentDate", "$inc", "$max", "$min", "$mul", "$pop",
         "$pull", "$pullAll", "$push", "$rename", "$set", "$setOnInsert", "$unset")
WIRE = ("wire.body", "wire.frame")
CLOCK = Ref("lower", Kind.WALL_TIME)


def seed():
    return [{"_id": 1, "last": Millis(0), "info": {"key": "keep"}},
            {"_id": 2, "last": "replace", "other": 5}]


def changes():
    return {"$currentDate": {"last": True, "created": {"$type": "date"},
                              "info.event": {"$type": "timestamp"}}}


def capture(step, *, first, wire=True):
    """Name only typed generated values. Check the same names in later reads."""
    dates = []

    def decorate(value, name):
        if type(value) is dict:
            return {key: decorate(item, name + "_" + key) for key, item in value.items()}
        if type(value) is list:
            return [decorate(item, name + "_" + str(i)) for i, item in enumerate(value)]
        if value not in (Kind.WALL_TIME, Kind.LOGICAL_TIME):
            return value
        if value is Kind.WALL_TIME:
            dates.append(Ref(name))
            if wire:
                value = WallFloor((CLOCK,))
        return Bind(name, value) if first else Ref(name)

    fields = dict(step.expect.fields)
    if step.command == "findAndModify":
        reply = step.expect if wire else fields["reply"]
        image = reply.fields["value"]
        result = {**reply.fields, "value": decorate(image, "row" + str(image["_id"]))}
        if wire:
            fields = result
        else:
            fields["reply"] = replace(reply, fields=result)
    else:
        require(step.command == "find", "time values must be read back")
        cursor = fields.get("cursor")
        rows = cursor.fields["firstBatch"] if wire else fields["rows"]
        result = [decorate(row, "row" + str(row["_id"])) for row in rows]
        if wire:
            fields["cursor"] = replace(cursor, fields={**cursor.fields, "firstBatch": result})
        else:
            fields["rows"] = result
    require(dates, "at least one generated date")
    rule = "date.image" if wire else "client.date_image"
    return replace(step, rules=(*step.rules, rule), expect=replace(step.expect, fields=fields)), dates


def clock(bounds=None):
    date = WallFloor(tuple(bounds)) if bounds else Bind(CLOCK.name, CLOCK.kind)
    return Step((*WIRE, "date.clock"), {"hello": 1, "$db": "admin"}, ok(localTime=date))


def timed(name, *, atomic=False, multi=False, upsert=False):
    m = Model("date_" + name, "dates_" + name)
    m.issue({"insert": m.collection, "documents": seed()})
    m.steps.append(clock())
    query = {} if multi else {"_id": 3 if upsert else 1}
    if atomic:
        m.issue({"findAndModify": m.collection, "query": query, "update": changes(),
                 "new": True, "upsert": upsert})
    else:
        op = {"q": query, "u": changes(), "multi": multi, "upsert": upsert}
        m.issue({"update": m.collection, "updates": [op]}, sequence="updates")
        read_all(m)
    m.steps[-1], dates = capture(m.steps[-1], first=True)
    m.steps.append(clock(dates))
    read_all(m)
    m.steps[-1], _ = capture(m.steps[-1], first=False)
    return m.finish()


def oplog(m, first):
    ns = m.database + "." + m.collection
    stamp = Bind("insert", Kind.LOGICAL_TIME) if first else Ref("insert")
    rows = [Contains({"ts": stamp, "ns": ns})]
    return Step((*WIRE, "wire.bson", "modify.empty_log"), {"find": "oplog.rs", "filter": {"ns": ns}, "$db": "local"},
                ok(cursor=Contains({"id": Long(0), "ns": "local.oplog.rs", "firstBatch": rows})))


def empty():
    m = Model("empty_modifiers", "no_changes", "empty_updates", profile="replica")
    m.issue({"insert": m.collection, "documents": [seed()[0]]})
    m.steps.append(oplog(m, True))
    for operator in EMPTY:
        op = {"q": {"_id": 1}, "u": {operator: {}}}
        m.issue({"update": m.collection, "updates": [op]}, sequence="updates")
    m.issue({"findAndModify": m.collection, "query": {"_id": 1}, "update": {"$currentDate": {}}, "new": True})
    m.steps.append(oplog(m, False))
    read_all(m)
    return m.finish()


def histories():
    yield timed("many", multi=True)
    yield timed("insert", upsert=True)
    yield timed("new", atomic=True)
    yield timed("new_insert", atomic=True, upsert=True)
    for spelling in ("Date", "Timestamp"):
        m = Model("date_reject_" + spelling, "dates_reject_" + spelling)
        m.issue({"insert": m.collection, "documents": seed()})
        bad = {"$currentDate": {"last": True, "created": {"$type": spelling}}}
        m.issue({"update": m.collection, "updates": [{"q": {"_id": 1}, "u": bad}]})
        m.issue({"findAndModify": m.collection, "query": {"_id": 2}, "update": bad})
        read_all(m)
        yield m.finish()


def clients():
    for atomic in (False, True):
        c = AtomicClient("dates_image" if atomic else "dates_many")
        c.insert(seed(), many=True)
        if atomic:
            c.modify("findOneAndUpdate", {"filter": {"_id": 2}, "update": changes(), "returnDocument": "After"})
        else:
            c.update({}, changes(), many=True)
            c.find({}, sort={"_id": 1})
        c.calls[-1], _ = capture(c.calls[-1], first=True, wire=False)
        c.update({"_id": 1}, {"$currentDate": {}})
        c.find({}, sort={"_id": 1})
        c.calls[-1], _ = capture(c.calls[-1], first=False, wire=False)
        yield c.finish()
