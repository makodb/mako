"""Bit-test filter, expression and CRUD witnesses on independent collections."""

from .aggregate_cases import run
from .array_cases import project
from .atomic_client import AtomicClient
from .bitwise import TESTS
from .histories import read_all
from .model import Model
from .terms import Binary, Long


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


def queries():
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
