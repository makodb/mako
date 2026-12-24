"""Exact scalar conversions, explicit null and error paths and typed writes."""

from math import inf, nextafter

from .aggregate_cases import compared_projection, published, run
from .array_cases import project
from .client import Client
from .conversions import NAMES, TYPES
from .decimal128 import NAN, SIGN, parse
from .histories import read_all
from .model import Model
from .terms import Binary, Decimal128, Long, Millis, ObjectId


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


def nonfinite_values():
    return (("nan", float("nan")), ("plus", inf), ("minus", -inf),
            ("decimal_nan", parse("NaN")), ("decimal_neg_nan", Decimal128(SIGN | NAN)),
            ("decimal_plus", parse("Infinity")), ("decimal_minus", parse("-Infinity")))


def floating_text():
    words = ("Infinity", "INF", "infinity", "+InFiNiTy", "-Infinity", "-INF", "-InFiNiTy",
             "-inf", "-infinity", "nan", "Nan", "NaN", "-NAN", "+NaN", "-nan")
    return docs(*words)


def floating_sets():
    yield from finite_sets()
    numbers = docs(*(v for _, v in nonfinite_values()))
    for name, rows, methods in (("nonfinite_numbers", numbers, ("$toString", "$toBool", "$toDecimal", "$toDouble")),
                                ("nonfinite_words", floating_text(), ("$toDouble", "$toDecimal"))):
        yield name, rows, [forms(op) for op in methods]
    # Deliberately distinguish conversion failure, null and missing.
    numbers = [*numbers, {"_id": 8, "v": None}, {"_id": 9}, {"_id": 10, "v": 1.5}]
    fallback = {k: conversion(k, onError="invalid", onNull="absent") for k in ("int", "long", "date")}
    yield "nonfinite_fallback", numbers, [project(**fallback)]


def finite_sets():
    large = 0xf0000000000000f
    integral = [Long(n) for n in (2**53 - 1, 2**53, 2**53 + 1, 2**53 + 3, -(2**53 + 3), large, 2**63 - 1)]
    values = [*integral, Millis(large), Millis(-large), parse("1.125000000000000000005"),
              parse("-2.015"), parse("0.1"), parse("1E+308"), parse("-3E-308")]
    yield "rounded_binary", docs(*values), [forms("$toDouble")]
    text = ("0.1", "-2.015", ".5", "+5", "+5.0e42", "-485.381e-8", "10000000000000000001",
            "1.125000000000000000005", "2.2250738585072014e-308", "1.7976931348623157e308")
    yield "binary_text", docs(*text), [forms("$toDouble")]
    doubles = (0.1, 1.25, -1.0, 0.0127, 724.8799725651578, -0.09645061728395000478,
               123456789012344.5, 123456789012345.5, 2.0**1000, 2.0**-1022, -float.fromhex("0x1.fffffffffffffp1023"))
    yield "rounded_decimal", docs(*doubles), [forms("$toDecimal")]
    decimals = ("2.02E200", "-0", "-0.0", "+0", "+0.0", "1E-6176", "9." + "9" * 33 + "E6144",
                "10000000000000000000000000000000001", "1.1250000000000000000000000000000001",
                "1." + "0" * 33 + "5", "-1." + "0" * 32 + "14")
    yield "decimal_text", docs(*decimals), [forms("$toDecimal")]
    for kind in ("double", "decimal"):
        bad = [invalid for target, _, _, invalid, _ in finite_rejections() if kind == target]
        rows = docs(*bad, "1.25e1", None)
        rows.append({"_id": len(rows) + 1})
        fallback = conversion(kind, onError="invalid", onNull="absent")
        yield "finite_fallback_" + kind, rows, [project(v=fallback)]


def finite_rejections():
    for label, sign in (("positive", ""), ("negative", "-")):
        yield "double", "overflow_" + label, sign + "1E308", sign + "1E309", "convert.double_range"
        yield "double", "underflow_" + label, sign + "3E-308", sign + "1E-1000", "convert.double_range"
        yield "double", "decimal_" + label, parse(sign + "1E308"), parse(sign + "1E309"), "convert.double_range"
        yield "decimal", "overflow_" + label, sign + "1E6144", sign + "1E6145", "convert.decimal_range"
        tiny = "-1E-6177" if sign else "1E-6178"
        yield "decimal", "underflow_" + label, sign + "1E-6176", tiny, "convert.decimal_range"
    for label, good, bad in (("point", ".5", ".5."), ("suffix", "5.5", "5.5f"), ("exponent", "1.5e-1", "1.5e-")):
        yield "double", label, good, bad, "convert.floating_syntax"
    yield "decimal", "exponent", "2.02E+1", "2.02E+", "convert.floating_syntax"


def finite_trials(*, driver):
    from .operator_trials import Subject, calculated

    for kind, label, good, bad, rule in finite_rejections():
        row = {"_id": 1, "v": bad, "valid": good}
        for op in ("$to" + kind.capitalize(), "$convert"):
            subject = Subject("expression", op, "finite_" + kind + "_" + label)

            def pipeline(field):
                expr = conversion(kind, field) if op == "$convert" else {op: field}
                return project(out=expr)

            yield calculated(subject, [row], pipeline("$valid"), pipeline("$v"), rule, driver=driver)


# Retain 34 significant digits and compare two rounding modes from
# the release's decimal tests. The published conversion examples have
# low discarded digits, which cannot distinguish the two predictions.
DECIMAL_DROPS = {"half": "15", "above": "06", "carry": "99"}


def decimal_comparison(label, sign, *, driver):
    name = "decimal_cut_" + label + ("_minus" if sign else "_plus")
    prefix = sign + "1." + "0" * 32
    rows = docs(*(prefix + pair for pair in ("04", "05", "14", DECIMAL_DROPS[label])))
    pipeline = forms("$toDecimal")
    toward_zero = []
    for row in rows:
        truncated = parse(row["v"][:-1])
        toward_zero.append({"_id": row["_id"], "short": truncated, "named": truncated, "numeric": truncated})
    if driver:
        return compared_projection(name, rows, pipeline, toward_zero,
                                   "client.round_decimal", "client.truncate_decimal")
    return published(run(name, rows, [pipeline]), "convert.truncate_decimal", toward_zero)


def decimal_comparisons(*, driver):
    for label in DECIMAL_DROPS:
        for sign in ("", "-"):
            yield decimal_comparison(label, sign, driver=driver)


def words_comparison(*, driver):
    rows = floating_text()
    pipeline = project(binary=conversion("double", onError="outside"),
                       decimal=conversion("decimal", onError="outside"))
    alternate = [{"_id": r["_id"], "binary": "outside", "decimal": "outside"} for r in rows]
    if driver:
        return compared_projection("numeric_spelling", rows, pipeline, alternate,
                                   "client.nonfinite_text", "client.numeric_spelling")
    return published(run("numeric_spelling", rows, [pipeline]), "convert.numeric_spelling", alternate)


def nonfinite_trials(*, driver):
    from .operator_trials import Subject, calculated

    for tag, n in nonfinite_values():
        row = {"_id": 1, "v": n, "valid": parse("1.5") if type(n) is Decimal128 else 1.5}
        for name in ("$toInt", "$toLong", "$toDate"):
            kind = NAMES[name]
            for op, label in ((name, tag), ("$convert", kind + "_" + tag)):
                subject = Subject("expression", op, "nonfinite_" + label)

                def pipeline(field):
                    expr = conversion(kind, field) if op == "$convert" else {op: field}
                    return project(out=expr)

                yield calculated(subject, [row], pipeline("$valid"), pipeline("$v"),
                                 "convert.nonfinite_error", driver=driver)


def histories():
    yield words_comparison(driver=False)
    yield from decimal_comparisons(driver=False)
    for name, rows, pipelines in floating_sets():
        yield run(name, rows, pipelines)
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
    yield words_comparison(driver=True)
    yield from decimal_comparisons(driver=True)
    for name, rows, pipelines in floating_sets():
        c = Client(name)
        c.insert(rows, many=True)
        for stages in pipelines:
            c.aggregate(stages)
        c.find({}, sort={"_id": 1})
        yield c.finish()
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
