"""Exercise the same numeric values as keys, operands and stored BSON."""

from dataclasses import replace

from .aggregate_cases import run
from .array_cases import project
from .client import Client
from .decimal128 import NAN, SIGN, parse
from .model import Model
from .terms import Decimal128, Long


DOUBLE_NAN = float("nan")
NEGATIVE_NAN = -DOUBLE_NAN
DECIMAL_NAN = Decimal128(SIGN | NAN)
BIG = 36_028_797_018_963_967
INDEX = {"key": {"v": 1}, "name": "values_1"}
INEQUALITIES = ("$lt", "$lte", "$gt", "$gte")


def documents(items):
    return [{"_id": i, "v": x} for i, x in enumerate(items)]


def ordinary():
    return documents([parse("0.10"), 0.1, 0.3, parse("0.3000"), parse("5.0100"), 5.01, parse("5.01"),
                      Long(BIG), float(BIG), parse(str(BIG)), parse(str(BIG + 1)),
                      -1, Long(-1), -1.0, parse("-1.000"), 0, Long(0), -0.0, parse("-0.000"), parse("0E+3"),
                      2.5, parse("2.50"), "0.1", False, True, None])


def edges():
    return documents([parse("-9E+6144"), -1.0e308, Long(-(2**63)), -(2.0**63), parse("-9223372036854775808"),
                      parse("-1E-6176"), -float.fromhex("0x1p-1074"), 0, parse("1E-6176"),
                      float.fromhex("0x1p-1074"), parse("9223372036854775807"), Long(2**63 - 1),
                      2.0**63, parse("9223372036854775808"), 1.0e308, parse("9E+6144")])


def special():
    return documents([float("-inf"), parse("-Infinity"), -3, 0, 3, parse("Infinity"), float("inf"),
                      DOUBLE_NAN, NEGATIVE_NAN, parse("NaN"), DECIMAL_NAN, None, "NaN", True])


def scan(name, rows, candidates, rule):
    model = Model("order_" + name, "ordered", "catalog_order_" + name)
    model.issue({"insert": model.collection, "documents": rows}, sequence="documents")
    for indexed in (False, True):
        if indexed:
            model.issue({"createIndexes": model.collection, "indexes": [INDEX]})
        options = {"hint": INDEX["name"] if indexed else {"$natural": 1}}
        for selector in candidates:
            model.issue({"find": model.collection, "filter": {"v": selector}, "sort": {"_id": 1}, **options})
            tag(model, rule, "order.access")
        for direction in (1, -1):
            model.issue({"find": model.collection, "sort": {"v": direction, "_id": 1}, **options})
            tag(model, "order.sort", "order.access")
    return model.finish()


def tag(model, *rules):
    step = model.steps[-1]
    model.steps[-1] = replace(step, rules=(*step.rules, *rules))


def bounds(values):
    return [{op: x} for x in values for op in INEQUALITIES]


def comparison():
    items = [(0.1, parse("0.10")), (0.3, parse("0.3")), (parse("5.01"), parse("5.0100")),
             (Long(BIG), float(BIG)), (Long(BIG), parse(str(BIG))), (-0.0, parse("0.00")),
             (parse("-1E-6176"), 0), (parse("1E-6176"), float.fromhex("0x1p-1074")),
             (DOUBLE_NAN, 5), (DOUBLE_NAN, DECIMAL_NAN), (parse("NaN"), parse("-Infinity")),
             (parse("Infinity"), float("inf")), (parse("0"), False), (True, 1), (None, parse("-1"))]
    rows = [{"_id": i, "a": a, "b": b} for i, (a, b) in enumerate(items)]
    operators = ("$eq", "$ne", "$cmp", *INEQUALITIES)
    stage = project(**{op[1:]: {op: ["$a", "$b"]} for op in operators})
    return rows, stage


def unique(build):
    name = "order_unique_" + ("build" if build else "write")
    model = Model(name, "numeric", "catalog_" + name)
    c = model.collection
    index = {"createIndexes": c, "indexes": [{**INDEX, "unique": True}]}
    if build:
        model.issue({"insert": c, "documents": documents([parse("0.10"), 0.1, parse("3.0"), Long(3)])})
        model.issue(index)
        tag(model, "order.unique")
        # With no installed index the same key can still be added.
        model.issue({"insert": c, "documents": [{"_id": 4, "v": 3}]})
    else:
        model.issue({"create": c})
        model.issue(index)
        values = [parse("0E+3"), -0.0, 0, False, parse("0.10"), 0.1, parse("0.1"),
                  parse("5.01"), parse("5.0100"), 5.01, Long(BIG), float(BIG), parse(str(BIG))]
        for row in documents(values):
            model.issue({"insert": c, "documents": [row]}, sequence="documents")
            tag(model, "order.unique")
        model.issue({"insert": c, "documents": [{"_id": 20, "v": Long(0)}, {"_id": 21, "v": "later"}]})
        tag(model, "order.unique")
    model.issue({"find": c, "sort": {"_id": 1}})
    tag(model, "order.unique")
    return model.finish()


def histories():
    yield scan("equal", ordinary(),
               [5.01, parse("5.01"), {"$eq": parse("-1")}, -1.0, Long(-1), parse("0.0"), 2.5, 0.1,
                {"$ne": parse("2.5")}, {"$in": [parse("0.10"), Long(-1), 0.3]},
                {"$nin": [Long(BIG), parse("5.01"), 0.1]}], "order.equal")
    yield scan("bounds", ordinary(), bounds([0.1, parse("0.3"), parse("5.01"), Long(BIG), float(BIG)]),
               "order.bounds")
    yield scan("limits", edges(), bounds([parse("0"), Long(2**63 - 1), parse("9223372036854775808"),
                                          parse("-1E-6176"), float.fromhex("0x1p-1074")]), "order.bounds")
    yield scan("special", special(),
               [DOUBLE_NAN, parse("NaN"), {"$ne": DOUBLE_NAN}, {"$in": [DECIMAL_NAN, 1000]},
                float("inf"), parse("-Infinity"), *bounds([DOUBLE_NAN, parse("NaN"), 1])], "order.special")
    rows, stage = comparison()
    case = run("order_expression", rows, [stage])
    first, expr, read = case.steps
    yield replace(case, steps=(first, replace(expr, rules=(*expr.rules, "order.expression")), read))
    yield unique(True)
    yield unique(False)


def clients():
    client = Client("numeric_compare")
    client.insert(ordinary(), many=True)
    for selector in (5.01, parse("5.01"), {"$gt": 0.1}, {"$lte": parse("0.3")},
                     {"$in": [parse("0.10"), Long(-1), 0.3]}):
        client.find({"v": selector}, sort={"_id": 1})
    client.find({}, sort={"v": 1, "_id": 1}, batchSize=5)
    yield client.finish()

    rows, stage = comparison()
    client = Client("numeric_relations")
    client.insert(rows, many=True)
    client.aggregate(stage, batchSize=4)
    yield client.finish()
