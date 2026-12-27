"""Find element projection on release fixtures and an independently drained cursor."""

from dataclasses import replace

from . import projection, stable_client
from .client import Client
from .model import Model
from .terms import Millis, ObjectId, Regex, check, require


SUITE = "element-projection"


def decode(item):
    if type(item) is list:
        return [decode(value) for value in item]
    if type(item) is dict:
        if set(item) == {"$date"}:
            return Millis(item["$date"])
        if set(item) == {"$oid"}:
            return ObjectId(bytes.fromhex(item["$oid"]))
        if set(item) == {"$regexLiteral"}:
            return Regex(item["$regexLiteral"])
        return {key: decode(value) for key, value in item.items()}
    return item


def examples(rows):
    for row in rows:
        spec, data, expected = (decode(row[key]) for key in ("projection", "input", "expected"))
        doc = {"_id": row["case"], **data}
        result = {**({"_id": doc["_id"]} if spec.get("_id", 1) else {}), **expected}
        pattern, = projection.apply([doc], spec, {}, set())
        check(pattern, result, {})
        yield str(row["case"]), [doc], {"projection": spec}

    # The release iterates across the two matching documents. Require their entire
    # first matches and use an extra document without an array for the C continuation.
    docs = [{"_id": 0, "x": [{"a": 1, "b": 2}, {"a": 2, "c": 3}, {"a": 1, "d": 5}],
             "y": [{"aa": 1, "bb": 2}, {"aa": 2, "cc": 3}, {"aa": 1, "dd": 5}]},
            {"_id": 1, "x": [{"a": 1, "b": 3}, {"a": -6, "c": 3}]}]
    yield "cursor", docs, {"projection": {"x": {"$elemMatch": {"a": 1}}}, "sort": {"_id": 1}, "batchSize": 1}


def trial(label, data, opts, driver):
    name = "element_projection_" + label
    if driver:
        c = Client(name)
        if label == "cursor":
            data = [*data, {"_id": 2}]
            opts = {**opts, "batchSize": 2}
        c.insert(data, many=True)
        c.find({}, **opts)
        call = c.calls[-1]
        c.calls[-1] = replace(call, rules=(*call.rules, "client.element_projection"))
        c.find({}, sort={"_id": 1})
        return next(stable_client.ordinary([c.finish()]))

    m = Model(name, "el_" + label)
    m.issue({"insert": m.collection, "documents": data})
    handle = m.issue({"find": m.collection, "filter": {}, **opts})
    if label == "cursor":
        require(handle is not None, "projection continuation")
        m.issue({"getMore": handle, "collection": m.collection})
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return m.finish()


def histories(rows, *, driver):
    for args in examples(rows):
        yield trial(*args, driver)
