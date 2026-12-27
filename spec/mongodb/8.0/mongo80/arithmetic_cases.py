"""BSON width, order, quantum and failure checks for aggregation arithmetic."""

from itertools import product

from .aggregate_cases import run
from .array_cases import project
from .client import Client
from .decimal128 import parse
from .terms import Long, Millis


OPERATORS = ("$add", "$subtract", "$multiply", "$divide")
MAX_DECIMAL = "9." + "9" * 33 + "E+6144"
MAX_DOUBLE = float.fromhex("0x1.fffffffffffffp+1023")


def pairs():
    # Keep integer and long magnitudes equal to expose accidental narrowing.
    inputs = (((10, Long(10), 12.5, parse("12.50")), (2, Long(2), 2.5, parse("2.50"))),
              ((-1, Long(-1), -0.125, parse("-0.125000")), (3, Long(3), 0.1, parse("3.000"))))
    rows = []
    for left, right in inputs:
        for a, b in product(left, right):
            rows.append({"_id": len(rows), "a": a, "b": b})
    return rows


def binary(op):
    return project(value={op: ["$a", "$b"]})


def boundaries():
    for op in OPERATORS[:3]:
        right = {"$add": 1, "$subtract": -1, "$multiply": 2}[op]
        samples = []
        for limit in (31, 63):
            wrap = int if limit == 31 else Long
            for sign in (1, -1):
                edge = wrap((1 << limit) - 1 if sign == 1 else -(1 << limit))
                extra = right if op == "$multiply" else sign * right
                samples.append((edge, extra))
                samples.append((edge, 1 if op == "$multiply" else 0))
        for sign in (1, -1):
            d = parse(("-" if sign < 0 else "") + MAX_DECIMAL)
            other = parse(("-" if sign > 0 else "") + MAX_DECIMAL)
            value = sign * MAX_DOUBLE
            samples.append((value, {"$add": value, "$subtract": -value, "$multiply": 2.0}[op]))
            samples.append((d, {"$add": d, "$subtract": other, "$multiply": 2}[op]))
        yield run("overflow_" + op[1:], [{"_id": i, "a": x, "b": y} for i, (x, y) in enumerate(samples)],
                  [binary(op)])


def dates():
    offsets = [0.5, 1.4, 1.5, 1.7, 2.5, -0.5, -1.5, -2.5]
    offsets.extend(parse(str(v)) for v in tuple(offsets))
    rows = [{"_id": i, "date": Millis(1683794065002), "ms": v} for i, v in enumerate(offsets)]
    yield run("date_fractions", rows, [
        project(add={"$add": ["$date", "$ms"]}, before={"$add": ["$ms", "$date"]},
                sub={"$subtract": ["$date", "$ms"]})])
    yield run("date_position", [{"_id": 1, "date": Millis(0)}], [
        project(first={"$add": ["$date", 1.5, 1.6, 1.5, 1.5]},
                between={"$add": [1.5, 1.6, "$date", 1.5, 1.5]},
                last={"$add": [1.5, 1.6, 1.5, 1.5, "$date"]})])
    for op, sign in (("$add", 1), ("$subtract", -1)):
        inputs = [Long(sign * (2**63 - 2)), sign * float(2**63), parse(str(sign * (2**63 - 2)))]
        row = {"_id": 1, "date": Millis(10), **{f"v{i}": v for i, v in enumerate(inputs)}}
        yield run("date_overflow_" + op[1:], [row],
                  [project(value={op: ["$date", f"$v{i}"]}) for i in range(len(inputs))])


def histories():
    for op in OPERATORS:
        yield run("widths_" + op[1:], pairs(), [binary(op)])
    yield from boundaries()
    yield from dates()
    yield run("arithmetic_identity", [{"_id": 1, "x": Long(5)}],
              [project(zero={"$add": []}, one={"$multiply": []}, single={"$add": ["$x"]})])
    yield run("arithmetic_null", [{"_id": 1, "x": None}],
              [project(add={"$add": [2, "$x"]}, multiply={"$multiply": ["$x", parse("5.1")]},
                       mid={"$multiply": [2, "$x", 3]}, divide={"$divide": [5, "$x"]},
                       zero={"$divide": ["$x", 0]}, decimal={"$divide": ["$x", parse("0")]})])
    yield run("arithmetic_wrong_types", [{"_id": 1, "x": "wrong", "d": Millis(0)}],
              [project(value={op: args}) for op, args in (
                  ("$add", ["$x", 1]), ("$multiply", [2, "$x"]), ("$divide", ["$x", 1]),
                  ("$subtract", [1, "$d"]), ("$divide", ["$d", 2]), ("$multiply", ["$d", 2]),
                  ("$add", ["$d", "$d"]))])
    yield run("arithmetic_divide_zero", [{"_id": 1, "a": 1}],
              [project(value={"$divide": ["$a", z]}) for z in (0, Long(0), 0.0, -0.0, parse("0"), parse("-0.00"))])
    yield run("decimal_range", [{"_id": 1, "a": parse("1E-6176"), "b": 3},
                                {"_id": 2, "a": parse("-1E-6176"), "b": Long(2)},
                                {"_id": 3, "a": parse("1"), "b": parse("3")},
                                {"_id": 4, "a": parse("2"), "b": parse("3")}], [binary("$divide")])


def clients():
    c = Client("arithmetic_widths")
    c.insert(pairs(), many=True)
    for op in OPERATORS:
        c.aggregate(binary(op), batchSize=7)
    c.find({}, sort={"_id": 1})
    yield c.finish()
