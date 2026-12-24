"""Numeric collation with separators, long runs, non-ASCII digits and multikey sorting."""

from dataclasses import dataclass, replace

from .client import Client
from .histories import read_all
from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Binary, Step


NAME = "collation_runs_"
SUITE = "numeric-collation"
MANUAL = ("1", "2", "2.1", "-2.1", "2.2", "2.10", "2.20", "-10", "10", "20", "20.1")


@dataclass(frozen=True)
class Sample:
    name: str
    labels: tuple
    target: object
    lexical: bool = True

    @property
    def selector(self):
        return {"label": self.target}

    def rows(self):
        return [{"_id": i, "label": value} for i, value in enumerate(self.labels, 1)]

    def selections(self):
        for enabled in ((True, False) if self.lexical else (True,)):
            collate = {"locale": "en_US", "numericOrdering": enabled}
            for selector in ({}, self.selector):
                yield selector, collate


def samples():
    yield Sample("manual", MANUAL, {"$lt": "2.10"})
    yield Sample("zeros", ("002", "01", "000", "0", "02", "2", "12", "10"), "2")
    yield Sample("embedded", ("r2part10", "r12part1", "r2part9", "r10part2", "r02part10"), "r2part10")
    yield Sample("plus", ("+2", "+10", "+1", "+25"), {"$lt": "+10"})
    yield Sample("exponent", ("2e2", "10e1", "2e10", "2e3", "3e1"), {"$lt": "3e1"})
    yield Sample("decimal_digits", ("2", "٢", "０２", "٢٥", "００７", "１０", "1٢"), "2",
                 lexical=False)
    prefix = "3" * 254
    yield Sample("boundary", ("4" * 254, "4" * 253, prefix, prefix + "2", prefix + "10",
                              "2" * 255, "3" * 253, prefix + "3" * 254 + "1"), {"$lt": "4" * 254})
    yield Sample("release", (["1000", "500"], ["2000", "60"]), {"$lt": "1000"})
    yield Sample("extrema", (["40", "400"], ["2", "900"], ["30", "10"], ["2", "800"], ["22"]),
                 {"$lt": "35"})


def wire(case):
    name = NAME + case.name
    m = Model(name, "items", "read_" + name)
    m.issue({"insert": m.collection, "documents": case.rows()})
    for selector, mode in case.selections():
        for direction in (1, -1):
            sort = {"label": direction, "_id": 1}
            m.issue({"find": m.collection, "filter": selector, "sort": sort, "collation": mode})
            m.issue({"aggregate": m.collection, "pipeline": [{"$match": selector}, {"$sort": sort}],
                     "cursor": {}, "collation": mode})
        if selector:
            m.issue({"count": m.collection, "query": selector, "collation": mode})
    read_all(m)
    return m.finish()


def client(case):
    c = Client(NAME + case.name)
    c.insert(case.rows(), many=True)
    for selector, mode in case.selections():
        for direction in (1, -1):
            sort = {"label": direction, "_id": 1}
            c.find(selector, sort=sort, collation=mode)
            c.aggregate([{"$match": selector}, {"$sort": sort}], collation=mode, wrapped=direction == -1)
        if selector:
            c.count(selector, collation=mode)
    c.find({}, sort={"_id": 1})
    for i, call in enumerate(c.calls):
        if "client.collated_read" in call.rules:
            c.calls[i] = replace(call, rules=(*call.rules, "client.numeric_strings"))
    return c.finish()


def rejected(driver):
    label = NAME + "invalid"
    m = Model(label, "items", ("c_" if driver else "w_") + label)
    m.issue({"insert": m.collection, "documents": [{"_id": 1, "label": "v2"}, {"_id": 2, "label": "v10"}]})
    for flag in (Binary(b"wrong"), "true", {}):
        cmd = {"find": m.collection, "sort": {"label": 1, "_id": 1},
               "collation": {"locale": "en_US", "numericOrdering": flag}, "$db": m.database}
        m.steps.append(Step((*WIRE, "collation.run_type"), cmd, failure(None)))
    for enabled in (True, False):
        m.issue({"find": m.collection, "sort": {"label": 1, "_id": 1},
                 "collation": {"locale": "en_US", "numericOrdering": enabled}})
    return monitored(m.finish(), "client.run_type") if driver else m.finish()


def histories(*, driver):
    for case in samples():
        yield client(case) if driver else wire(case)
    yield rejected(driver)
