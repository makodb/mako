"""Exact scalar conversions, explicit null and error paths and typed writes."""

from math import inf, nextafter

from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .conversions import NAMES, TYPES
from .decimal128 import parse
from .histories import read_all
from .model import Model
from .terms import Binary, Long, Millis, ObjectId


def docs(*values):
    return [{"_id": i, "v": v} for i, v in enumerate(values, 1)]


def conversion(target, path="$v", **options):
    return {"$convert": {"input": path, "to": target, **options}}


def forms(op):
    kind = NAMES[op]
    code = next(n for n in TYPES if TYPES[n] == kind)
    return project(short={op: "$v"}, named=conversion(kind), numeric=conversion(code))


def exact():
    return docs(True, False, 0, Long(-27), 2.5, -7.875, parse("6.25"), parse("-1.000"), "42")


def flags():
    return docs(False, True, 0, -3, Long(0), 0.0, parse("-0.000"), parse("0.01"), "", "false", "0",
                [], {}, Millis(0), ObjectId(bytes(12)), Binary(b""))


def decimal_sources():
    return docs(True, 7, Long(2**63 - 1), "-5.5", "0.2500", parse("2.50"), Millis(-23))


def identity():
    return docs("5ab9cbfa31c2ab715d42129e", "5AB9CBFA31C2AB715D42129E", "00" * 12)


def fallbacks():
    return [{"_id": 1, "v": "23"}, {"_id": 2, "v": None}, {"_id": 3, "v": "oops"},
            {"_id": 4}, {"_id": 5, "v": "1.0"}, {"_id": 6, "v": Long(2**31)}, {"_id": 7, "v": []}]


def recover():
    return project(annotated=conversion("int", onNull={"absent": "$_id"}, onError={"error": "$_id"}),
                   safe=conversion("int", onError=None), tag=conversion(16, onError="invalid", onNull=-1))


def histories():
    yield run("truth_values", flags(), [forms("$toBool")])
    yield run("numeric_casts", exact(), [forms(op) for op in ("$toInt", "$toLong", "$toDouble", "$toString")])
    yield run("decimal_casts", decimal_sources(), [forms("$toDecimal")])
    yield run("double_precision", docs(2.5), [forms("$toDecimal")])
    yield run("int_edges", docs(-(2**31), 2**31 - 1, Long(-(2**31)), Long(2**31 - 1),
                              str(-(2**31)), str(2**31 - 1)),
              [forms("$toInt")])
    for name, item in (("positive_double", 2147483647.5), ("negative_double", -2147483648.5),
                       ("positive_decimal", parse("2147483647.99")), ("negative_decimal", parse("-2147483648.99"))):
        h = run("int_" + name, docs(item), [forms("$toInt")])
        if type(item) is float:
            rows = [{"_id": 1, "short": int(item), "named": int(item), "numeric": int(item)}]
            h = published(h, "convert.double_edge", rows)
        yield h
    for name, inputs in (("int_guarded", (-2147483648.5, 2147483647.5, -2147483649.0, 2147483648.0)),
                         ("int_neighbors", (nextafter(-2**31, -inf), nextafter(2**31 - 1, inf),
                                            -2147483648.0, 2147483647.0,
                                            nextafter(-2**31, inf), nextafter(2**31 - 1, -inf)))):
        h = run(name, docs(*inputs), [project(value=conversion("int", onError="outside"))])
        rows = [{"_id": i, "value": int(n) if -2**31 <= int(n) < 2**31 else "outside"}
                for i, n in enumerate(inputs, 1)]
        yield published(h, "convert.double_edge", rows)
    yield run("long_edges", docs(str(-(2**63)), str(2**63 - 1), parse("-9223372036854775808.5"),
                                parse("9223372036854775807.5"), Long(-(2**63)), Long(2**63 - 1)),
              [forms("$toLong")])
    yield run("date_numeric", docs(Millis(-1234567), Millis(0), Millis(1522127087890)),
              [forms(op) for op in ("$toLong", "$toDouble", "$toDecimal")])
    yield run("objectid_cast", identity(), [forms("$toObjectId"),
              project(roundtrip={"$toString": {"$toObjectId": "$v"}})])
    yield run("missing_casts", [{"_id": 1}, {"_id": 2, "v": None}],
              [forms(op) for op in NAMES if op != "$toDate"])
    yield run("cast_fallback", fallbacks(), [recover()])
    targets = [{"_id": i, "target": kind, "v": s} for i, (kind, s) in enumerate(
        (("int", "5"), ("long", "5"), (8, "false"), (1, "-0.5"), ("decimal", "5.00")), 1)]
    yield run("target_from_path", targets, [project(result=conversion("$target"))])
    for op, invalid in (("$toInt", ["-5.0", "0x6400", Long(2**31), Long(-(2**31)-1), 2147483648.0]),
                        ("$toLong", ["0x6400", "1.5", str(2**63), parse("-9223372036854775809")]),
                        ("$toDouble", ["0x6400"]), ("$toDecimal", ["0x6400"]),
                        ("$toObjectId", ["a" * 23, "0" * 23 + "x", "0" * 25])):
        for i, item in enumerate(invalid):
            yield run(f"bad_cast_{op[1:]}_{i}", docs(item), [
                project(fallback=conversion(NAMES[op], onError="failed")),
                project(short={op: "$v"}), project(named=conversion(NAMES[op]))])
    m = Model("convert-write", "converted")
    m.issue({"insert": m.collection, "documents": fallbacks()})
    calc = conversion("long", onError=Long(-1), onNull=Long(0))
    stages = [{"$set": {"count": calc}}]
    m.issue({"update": m.collection, "updates": [{"q": {}, "u": stages, "multi": True}]})
    read_all(m)
    yield m.finish()


def clients():
    c = Client("cast_scalar")
    c.insert(exact(), many=True)
    for op in ("$toLong", "$toDouble", "$toString"):
        c.aggregate(forms(op), batchSize=4)
    yield c.finish()
    c = Client("cast_recover")
    c.insert(fallbacks(), many=True)
    c.aggregate(recover(), wrapped=True, batchSize=2)
    yield c.finish()
    c = Client("cast_decimal")
    c.insert(decimal_sources(), many=True)
    c.aggregate(forms("$toDecimal"), batchSize=3)
    yield c.finish()
