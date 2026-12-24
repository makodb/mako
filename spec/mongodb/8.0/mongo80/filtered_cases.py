"""Nested array selection, conflict boundaries and original or updated images."""

from dataclasses import dataclass

from . import date_cases
from .atomic_client import AtomicClient
from .histories import read_all
from .model import Model
from .terms import Number, require


@dataclass(frozen=True)
class Change:
    name: str
    values: list
    update: dict
    filters: list | None = None
    collation: dict | None = None
    upsert: bool = False
    conflict: bool = False
    multi: bool = False

    def data(self):
        return [{"_id": index, "a": row} for index, row in enumerate(self.values, 1)] if not self.upsert else []

    def query(self):
        if self.upsert:
            return {"_id": 1, "a": self.values[0]}
        return {} if self.multi else {"_id": 1}


def selectors():
    rows = [[{"kind": "quiz", "scores": [7, 8, 9]}, {"kind": "exam", "scores": [10]},
             {"kind": "quiz", "scores": []}, {"kind": "quiz", "scores": [9]}]]
    threshold = {"score": {"$gte": 8}}
    quiz = {"part.kind": "quiz"}
    yield Change("named", rows, {"$inc": {"a.$[part].scores.$[score]": 2}}, [threshold, quiz])
    yield Change("all_then_named", rows, {"$inc": {"a.$[].scores.$[score]": -1}}, [threshold])
    yield Change("named_then_all", rows, {"$mul": {"a.$[part].scores.$[]": 2}}, [quiz])
    yield Change("matrix", [[[0, 1], [], [1, 0, 0]]], {"$set": {"a.$[].$[j]": 2}}, [{"j": 0}])
    yield Change("cube", [[[[0, 1], [2]], [[3]]]], {"$inc": {"a.$[].$[].$[]": 2}})
    yield Change("empty", [[]], {"$set": {"a.$[]": 7}})
    yield Change("multiple", [[0, 1, 0], [1], [0], [], [2, 0, 0, 0]],
                 {"$set": {"a.$[v]": 5}}, [{"v": 0}], multi=True)
    for op in ("$or", "$and", "$nor"):
        yield Change(op[1:], [[0, 1, 3, 4]], {"$set": {"a.$[x2]": 2}},
                     [{op: [{"x2": {"$gt": 0}}, {"x2": {"$lt": 3}}]}])
    for strength in (1, 2, 3):
        yield Change("french_" + str(strength), [["café", "cafe", "CAFÉ", "CAFE", "bar"]],
                     {"$set": {"a.$[word]": "seen"}}, [{"word": "café"}], {"locale": "fr", "strength": strength})


def actions():
    for op, value in (("$set", 6), ("$unset", True), ("$inc", 2), ("$mul", 3), ("$min", 1),
                      ("$max", 3), ("$bit", {"or": 10})):
        for kind, pos, where in (("some", "$[i]", [{"i": {"$gte": 2}}]), ("all", "$[]", None)):
            yield Change(op[1:] + "_" + kind, [[0, 2, 1, 4, 2]], {op: {"a." + pos: value}}, where)
    yield Change("unset_child", [[{"x": 1, "v": 7}, {"x": 2, "v": 8}, {"x": 1}]],
                 {"$unset": {"a.$[i].v": True}}, [{"i.x": 1}])
    yield Change("unset_missing", [[{"x": 1}]], {"$unset": {"a.$[].absent": 1}})
    yield Change("set_type", [[0, 1, 1]], {"$set": {"a.$[i]": True}}, [{"i": 1}])
    yield Change("no_change", [[2, 3]], {"$set": {"a.$[i]": 2}}, [{"i": 2}])
    yield Change("insert_only_existing", [[2, 0]], {"$setOnInsert": {"a.$[]": 8}})
    for op, arg in (("$pop", 1), ("$pullAll", [0, 2]), ("$pull", 1), ("$push", 4),
                    ("$push", {"$each": [8, 3], "$position": 0, "$slice": 3})):
        name = op[1:] + ("_each" if type(arg) is dict else "")
        for kind, pos, where in (("some", "$[i]", [{"i": 0}]), ("all", "$[]", None)):
            yield Change(name + "_" + kind, [[[0, 1, 2], [1, 2], [0, 2, 0], []]],
                         {op: {"a." + pos: arg}}, where)
    for kind, pos, where in (("some", "$[i]", [{"i.x": 1}]), ("all", "$[]", None)):
        yield Change("set_add_" + kind, [[{"x": 1, "v": []}, {"x": 1, "v": [3]}, {"x": 2, "v": []}]],
                     {"$addToSet": {"a." + pos + ".v": 3}}, where)
        yield Change("clock_" + kind, [[{"x": 1}, {"x": 2}, {"x": 1}]],
                     {"$currentDate": {"a." + pos + ".when": True, "a." + pos + ".stamp": {"$type": "timestamp"}}},
                     where)
        for op in ("$set", "$setOnInsert"):
            yield Change("upsert_" + op[1:] + "_" + kind, [[{"x": 1}, {"x": 2}, {"x": 1}]],
                         {op: {"a." + pos + ".v": 3}}, where, upsert=True)


def overlaps():
    rows = [[{"x": 0, "b": [{"y": 0, "c": 0, "d": 0}]},
             {"x": 1, "b": [{"y": 0, "c": 0}, {"y": 1, "c": 0}]}]]
    first = "a.$[i].b.$[k].c"
    for label, second, x, y, collision in (
            ("same_field", "a.$[j].b.$[k].c", 1, None, True),
            ("outer_disjoint", "a.$[j].b.$[k].c", 0, None, False),
            ("sibling", "a.$[j].b.$[k].d", 1, None, False),
            ("intersect", "a.$[j].b.$[m].c", 1, 0, True),
            ("inner_disjoint", "a.$[j].b.$[m].c", 1, 1, False)):
        filters = [{"k.y": 0}, {"i.x": 1}, {"j.x": x}]
        if y is not None:
            filters.append({"m.y": y})
        yield Change(label, rows, {"$set": {first: 1, second: 2}}, filters, conflict=collision)
    yield Change("two_modifiers", [[{"x": 1, "v": 4}, {"x": 2, "v": 5}]],
                 {"$set": {"a.$[i].x": 2}, "$inc": {"a.$[j].v": 3}}, [{"i.x": 1}, {"j.x": 1}])
    yield Change("late_collision", [[{"x": 1, "v": 1}, {"x": 2, "v": 2}]],
                 {"$set": {"a.$[].v": 3, "a.$[i].v": 4}}, [{"i.x": 2}], conflict=True)


def cases():
    for group in (selectors, actions, overlaps):
        for case in group():
            yield "array_" + case.name, case, None
            if not case.multi:
                yield "array_after_" + case.name, case, "After"
    for case in selectors():
        if case.name in ("named", "matrix", "empty"):
            yield "array_before_" + case.name, case, "Before"


def raw(name, case, image):
    m = Model(name, name)
    if docs := case.data():
        m.issue({"insert": name, "documents": docs})
    timed = "$currentDate" in case.update
    if timed:
        m.steps.append(date_cases.clock())
    opts = {}
    if case.filters:
        opts["arrayFilters"] = case.filters
    if case.upsert:
        opts["upsert"] = True
    if case.collation:
        opts["collation"] = case.collation
    if image is None:
        op = {"q": case.query(), "u": case.update, "multi": case.multi, **opts}
        m.issue({"update": name, "updates": [op]}, sequence="updates")
        error = "writeErrors" in m.steps[-1].expect.fields
        require(m.steps[-1].expect.fields["ok"] == Number(1), "update envelope")
    else:
        m.issue({"findAndModify": name, "query": case.query(), "update": case.update, "new": image == "After", **opts})
        error = "code" in m.steps[-1].expect.fields
    require(error == case.conflict, "expected nested conflict classification")
    if timed:
        if image is None:
            read_all(m)
        m.steps[-1], dates = date_cases.capture(m.steps[-1], first=True)
        m.steps.append(date_cases.clock(dates))
    read_all(m)
    if timed:
        m.steps[-1], _ = date_cases.capture(m.steps[-1], first=False)
    return m.finish()


def client(name, case, image):
    c = AtomicClient(name)
    if docs := case.data():
        c.insert(docs, many=True)
    if image is None:
        c.update(case.query(), case.update, many=case.multi, upsert=case.upsert, compare=case.collation,
                 array_filters=case.filters)
    else:
        options = {"filter": case.query(), "update": case.update, "returnDocument": image, "upsert": case.upsert}
        if case.filters:
            options["arrayFilters"] = case.filters
        if case.collation:
            options["collation"] = case.collation
        c.modify("findOneAndUpdate", options)
    require(c.calls[-1].expect.fields["success"] is not case.conflict, "C conflict classification")
    timed = "$currentDate" in case.update
    if timed:
        if image is None:
            c.find({}, sort={"_id": 1})
        c.calls[-1], _ = date_cases.capture(c.calls[-1], first=True, wire=False)
    c.find({}, sort={"_id": 1})
    if timed:
        c.calls[-1], _ = date_cases.capture(c.calls[-1], first=False, wire=False)
    return c.finish()


def histories():
    return tuple(raw(*example) for example in cases())


def clients():
    return tuple(client(*example) for example in cases())
