"""Bit-test filter, expression and CRUD witnesses on independent collections."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .atomic_client import AtomicClient
from .bitwise import TESTS, test as bit_test
from .client import ComparedCall
from .decimal128 import parse
from .histories import read_all
from .model import Model
from .terms import Binary, Long, SourceReview


def documents():
    operands = [0, 1, 2, 20, 34, 35, -1, -5, Long(2**62), Long(-(2**63)), Long(2**63 - 1),
                35.0, 35.5, float(2**63), "35", True, None, Binary(b"\x23"),
                Binary(b"\x00\x01"), Binary(b"\xff"), Binary(bytes(25) + b"\x01")]
    return [{"_id": i, "v": n} for i, n in enumerate(operands)] + [{"_id": len(operands)}]


def operands():
    return [{"_id": 1, "x": 2, "y": 3}, {"_id": 2, "x": -5, "y": 7},
            {"_id": 3, "x": Long(2**62), "y": 3}, {"_id": 4, "x": -1, "y": Long(-(2**63))},
            {"_id": 5, "x": Long(5), "y": Long(3)}]


def calculate():
    return project(both={"$bitAnd": ["$x", "$y"]}, either={"$bitOr": ["$x", "$y"]},
                   different={"$bitXor": ["$x", "$y"]}, invert={"$bitNot": "$x"},
                   other={"$bitNot": ["$y"]}, mask={"$bitAnd": ["$x", Long(255), 7]},
                   composed={"$bitXor": [{"$bitOr": ["$x", "$y"]}, {"$bitAnd": ["$x", "$y"]}]})


def indexed(values):
    return [{"_id": i, "v": value} for i, value in enumerate(values, 1)] + [{"_id": len(values) + 1}]


def edge_groups():
    numbers = [0, 1, -1, 2, 3, 54, 54.5, float(2**63), float(-(2**63)), 1.1, True, None, "", {}]
    arrays = [[], [0], [None, 0.1], [1.1, 54], [1, 2], [3, 0], [3], [1, 3, 2, 1],
              [[3]], [{"flag": 1}, {"flag": 2}], [Binary(b"\x03")]]
    values = indexed([*numbers, *arrays, Binary(b""), Binary(b"\x03")])
    decimals = [parse(v) for v in ("0", "-0", "54.00", "-1", "-5.5", "0.01", "1E+4",
                                   "9007199254740993", "9223372036854775807", "9223372036854775808",
                                   "-9223372036854775808", "-9223372036854775809", "1E+100",
                                   "NaN", "Infinity", "-Infinity")]
    payload = bytes(range(16))
    binary = [Binary(payload, tag) for tag in range(5)]
    sparse = Binary(bytes(256) + b"\x04")
    for op in TESTS:
        label = op[1:]
        for group, docs, masks in (
                ("empty", values, (0, [], Long(0), -0.0, Binary(b""), Binary(bytes(18)))),
                ("array", values, (3, [0], [Long(0), 1.0, 1], Binary(b"\x03"))),
                ("decimal", indexed(decimals), (0, 1, Long(54), [63, 88])),
                ("numeric", values, (54.0, float(2**53), parse("54.0"), [parse("0"), 1], Long(2**63 - 1))),
                ("binary", indexed(binary), (256, [8], [0], [32], [64, 65], Binary(payload, 1),
                                             Binary(payload, 2), Binary(payload, 3), Binary(payload, 4))),
                ("legacy", indexed([Binary(b"\x80", 2), Binary(b"\x80"), Binary(b"\x01"), 1, 128, -1,
                                    Binary(b"\x01\x00\x00\x00\x80")]),
                 ([0], [7], [39], Binary(b"\x80", 2), Binary(b"\x00", 2), Binary(b"\x80"))),
                ("sparse", indexed([sparse, Binary(b"\xff"), -1, Long(-(2**63)), 0]),
                 ([1024], sparse, [2050], [2**31 - 1]))):
            yield f"{label}_{group}", docs, [{"v": {op: mask}} for mask in masks]
    both = {"$bitsAllSet": 1, "$bitsAllClear": 2}
    yield "bits_compound", values, [{"v": both}, {"v": {"$elemMatch": both}},
                                   {"v.0": {"$bitsAllSet": 3}}, {"v.flag": {"$bitsAnySet": 1}}]


def decoded_ids(rows, selector):
    """Independent interpretation from the caller's binary data accessors."""
    name, operand = next(iter(selector["v"].items()))

    def decoded(value):
        return Binary(value.data) if type(value) is Binary and value.subtype == 2 else value

    test = bit_test(name, decoded(operand), set())
    return [{"_id": r["_id"]} for r in rows if "v" in r and test([decoded(r["v"])])]


def interpreted(step, rows, selector, *, client):
    alternate = decoded_ids(rows, selector)
    fields = step.expect.fields
    if client:
        call = replace(step, rules=(*step.rules, "client.bits_legacy"))
        result = replace(step.expect, fields={**fields, "rows": alternate})
        return ComparedCall.alongside(call, "client.bits_decoded", result)
    cursor = fields["cursor"]
    result = replace(cursor, fields={**cursor.fields, "firstBatch": alternate})
    reply = replace(step.expect, fields={**fields, "cursor": result})
    return replace(step, review=SourceReview("bits.decoded", reply))


def edge_queries():
    for name, rows, selectors in edge_groups():
        model = Model("test_" + name, "flags_" + name)
        model.issue({"insert": model.collection, "documents": rows})
        for selector in selectors:
            model.issue({"find": model.collection, "filter": selector, "sort": {"_id": 1},
                         "projection": {"_id": 1}})
            if name.endswith(("_binary", "_legacy")):
                model.steps[-1] = interpreted(model.steps[-1], rows, selector, client=False)
        read_all(model)
        yield model.finish()


def edge_clients():
    for name, rows, selectors in edge_groups():
        client = AtomicClient(name)
        client.insert(rows, many=True)
        for selector in selectors:
            client.find(selector, sort={"_id": 1}, projection={"_id": 1})
            if name.endswith(("_binary", "_legacy")):
                client.calls[-1] = interpreted(client.calls[-1], rows, selector, client=True)
        client.find({}, sort={"_id": 1})
        yield client.finish()


def queries():
    yield from edge_queries()
    for operator in TESTS:
        label = operator[1:]
        m = Model("test_" + label, "flags_" + label)
        m.issue({"insert": m.collection, "documents": documents()})
        for mask in (35, [0, 1, 5], Binary(b"\x23"), Long(1 << 62), [63, 200],
                     [8], Binary(b"\x00\x01"), [200], Binary(bytes(25) + b"\x01")):
            selector = {"v": {operator: mask}}
            m.issue({"find": m.collection, "filter": selector, "sort": {"_id": 1}, "projection": {"_id": 1}})
        selector = {"v": {operator: [1, 5]}}
        m.issue({"count": m.collection, "query": selector})
        m.issue({"distinct": m.collection, "key": "_id", "query": selector})
        m.issue({"aggregate": m.collection, "pipeline": [{"$match": selector}, {"$sort": {"_id": 1}}],
                 "cursor": {}})
        read_all(m)
        yield m.finish()
        m = Model("invalid_" + label, "invalid_" + label)
        m.issue({"insert": m.collection, "documents": [{"_id": 0, "v": 2}]})
        for bad in (-1, [-1, 2]):
            m.issue({"find": m.collection, "filter": {"v": {operator: bad}}})
        read_all(m)
        yield m.finish()

    m = Model("bits_write", "flag_mutation")
    m.issue({"insert": m.collection, "documents": documents()})
    m.issue({"update": m.collection, "updates": [
        {"q": {"v": {"$bitsAnySet": Binary(b"\x00\x01")}}, "u": {"$set": {"tag": True}}, "multi": True}]})
    read_all(m)
    m.issue({"findAndModify": m.collection, "query": {"v": {"$bitsAllSet": [200, 0]}},
             "sort": {"_id": 1}, "update": {"$set": {"first": True}}, "new": True})
    m.issue({"delete": m.collection, "deletes": [{"q": {"v": {"$bitsAllClear": 35}}, "limit": 0}]})
    read_all(m)
    yield m.finish()


def expressions():
    yield run("bitwise", operands(), [calculate()])
    yield run("bitwise_identity", [{"_id": 0, "x": None}], [
        project(a={"$bitAnd": []}, o={"$bitOr": []}, x={"$bitXor": []}),
        project(a={"$bitAnd": [2, "$x"]}, o={"$bitOr": ["$x", 3]},
                x={"$bitXor": [Long(-1), "$x"]}, n={"$bitNot": "$x"}),
    ])
    for op in ("$bitAnd", "$bitOr", "$bitXor", "$bitNot"):
        yield run("invalid_" + op[1:], [{"_id": 1, "s": "5", "n": 5.0}], [
            project(out={op: field if op == "$bitNot" else [1, field]}) for field in ("$s", "$n")
        ])


def histories():
    yield from queries()
    yield from expressions()


def clients():
    yield from edge_clients()
    c = AtomicClient("bit_checks")
    c.insert(documents(), many=True)
    for op, mask in zip(TESTS, (35, [0, 1, 5], Binary(b"\x00\x01"), [200]), strict=True):
        selector = {"v": {op: mask}}
        c.find(selector, sort={"_id": 1})
        c.count(selector)
    c.update({"v": {"$bitsAnySet": [200]}}, {"$set": {"flag": True}}, many=True)
    c.delete({"v": {"$bitsAnyClear": 35}}, many=True)
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = AtomicClient("bit_math")
    c.insert(operands(), many=True)
    c.aggregate(calculate(), batchSize=2)
    c.find({}, sort={"_id": 1})
    yield c.finish()
