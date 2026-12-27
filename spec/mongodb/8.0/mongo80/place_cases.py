"""Published rounding, truncation and remainder boundaries across BSON widths."""

from dataclasses import replace

from . import round_types
from .aggregate_cases import published, run
from .array_cases import project
from .client import Client
from .decimal128 import parse
from .numeric_order_cases import DOUBLE_NAN, documents
from .operator_trials import failure
from .terms import Binary, BsonLimit, Decimal128, DecimalResult, Long, fail


def pairs(values):
    return [{"_id": i, "v": x, "p": y} for i, (x, y) in enumerate(values)]


def rounding():
    return project(rounded={"$round": ["$v", "$p"]}, truncated={"$trunc": ["$v", "$p"]})


def widths():
    return pairs([(2**31 - 1, -1), (-(2**31), -2), (Long(2**31 - 1), Long(-1)),
                  (Long(2**63 - 1), 0), (Long(-(2**63)), parse("0.0")),
                  (Long(2**63 - 1), -2), (Long(-(2**63)), -2),
                  (Long(2**53 + 1), 1.0), (Long(2**53 + 1), -1.0),
                  (15, -1.0), (25, parse("-1")), (Long(-15), -1), (Long(-25), Long(-1))])


def fractions():
    return pairs([(sign * x, p) for sign in (1, -1)
                  for x, p in ((0.05, 1), (0.15, 1.0), (0.25, Long(1)), (0.35, parse("1.00")),
                               (0.1, 1), (0.3, 1), (1.298, 0), (1.298, 1), (23.298, -1),
                               (4.56, 2), (2.675, 2), (0.125, 2), (4.625, 2), (2.5, 0), (3.5, 0))])


def decimals():
    return pairs([(parse(sign + x), p) for sign in ("", "-")
                  for x, p in (("0.05", 1), ("0.15", Long(1)), ("0.25", 1.0), ("0.35", parse("1.00")),
                               ("0.30", 1), ("4.56", 2), ("1.298", 1), ("23.298", -1), ("2.675", 2), ("99.95", 1),
                               ("1.298912343250054252245154325", Long(20)), ("1.2", 4),
                               ("1234567890123456789012345678901234", 3),
                               ("30000000000000000000000.14159000000", 12))])


def directed():
    return project(positive={"$abs": "$v"}, up={"$ceil": "$v"}, down={"$floor": "$v"})


def extremes():
    return documents([DOUBLE_NAN, float("inf"), -float("inf"), parse("NaN"), parse("Infinity"),
                      parse("-Infinity"), None])


def modular():
    for x in (13, Long(13), 13.25, parse("13.250")):
        for y in (3, Long(3), 3.0, parse("3.00")):
            yield x, y
    yield from [(-13, -5), (-13.25, 2.0), (Long(-13), -5.0), (parse("-13.25"), parse("2.5")),
                (parse("13.25"), parse("-2.5")), (parse("-13.25"), parse("-2.5")),
                (9.9, 2.3), (Long(800000000000), Long(300000000000)),
                (Long(-2**63), -1), (-(2**31), -1), (Long(2**63 - 1), 2),
                (10, DOUBLE_NAN), (DOUBLE_NAN, 10), (10, float("inf")), (10, -float("inf")),
                (float("inf"), 10), (-float("inf"), 10)]


def cases():
    yield "widths", widths(), rounding(), "places.widths"
    yield "lower", pairs([(-(2**31), -1)]), rounding(), "places.negative"
    yield "lower_long", pairs([(Long(-(2**31)), -1)]), rounding(), "places.negative"
    yield "fractions", fractions(), rounding(), "places.fractions"
    yield "decimals", decimals(), rounding(), "places.decimals"
    yield "directed", documents([Long(2**63 - 1), Long(-7), 2, 0.9, -1.2, parse("1.7"),
                                 parse("-1.7"), parse("40"), None]), directed(), "directed.ordinary"
    yield "special", extremes(), project(rounded={"$round": "$v"}, truncated={"$trunc": "$v"},
                                         at={"$round": ["$v", 2]}, cut={"$trunc": ["$v", -1]}), "places.special"
    yield "infinite", documents([DOUBLE_NAN, float("inf"), -float("inf"), parse("NaN")]), directed(), "directed.binary"
    for op in ("$ceil", "$floor"):
        for label, sign in (("plus", ""), ("minus", "-")):
            rows = documents([parse(sign + "Infinity")])
            yield op[1:] + "_" + label, rows, project(result={op: "$v"}), "directed.infinite"
    yield "absent", [{"_id": 1}, {"_id": 2, "v": 1}, {"_id": 3, "v": 1, "p": None},
                     {"_id": 4, "v": None, "p": 0}], rounding(), "places.absent"
    yield "remainders", pairs(modular()), project(remainder={"$mod": ["$v", "$p"]}), "modulus.values"


def results(rows):
    # The remainder test specifies the decimal value and type, without
    # selecting a particular exponent for the mixed-width result.
    for row in rows:
        if type(row.get("remainder")) is Decimal128:
            yield {**row, "remainder": DecimalResult(row["remainder"])}
        else:
            yield row


def zero_rejections(plan):
    """Keep exact codes and score the failed-command requirement separately."""
    for i, step in enumerate(plan.steps):
        if "modulus.zero" in step.rules:
            plan = published(plan, "modulus.rejection", failure(None), i)
    return plan


def histories():
    for name, rows, pipeline, rule in cases():
        h = run("place_" + name, rows, [pipeline])
        insert, query, read = h.steps
        cursor = query.expect.fields["cursor"]
        batch = list(results(cursor.fields["firstBatch"]))
        cursor = replace(cursor, fields={**cursor.fields, "firstBatch": batch})
        predicate = replace(query.expect, fields={**query.expect.fields, "cursor": cursor})
        query = replace(query, expect=predicate, rules=(*query.rules, rule))
        if name in ("lower", "widths"):
            query = round_types.compare(query, rows)
        elif rule == "directed.infinite":
            query = round_types.compare(query, rows, directed=True)
        yield replace(h, steps=(insert, query, read))
    for op in ("$round", "$trunc"):
        def attempt(*args):
            return project(result={op: list(args)})

        h = run("place_max_" + op[1:], documents([parse("1.298")]), [attempt("$v", parse("100"))])
        yield published(h, "numeric.precision", fail())
        sample = [{"_id": 0, "v": 1, "raw": Binary(b""), "symbol": BsonLimit.MAX_KEY}]
        yield run("place_invalid_" + op[1:], sample, [
            attempt(1, 2, 3), attempt("$raw"), attempt("$symbol"), attempt(0, "$raw"),
            attempt(1, 10.5), attempt(1, parse("1.4")), attempt(0, DOUBLE_NAN), attempt(0, parse("NaN")),
            *(attempt(1, p) for p in (-21.0, 101.0, parse("-21"), parse("101")))])
    for label, x in (("positive", Long(2**63 - 2)), ("negative", Long(-(2**63)))):
        yield run("place_overflow_" + label, documents([x]), [project(result={"$round": ["$v", -1]})])
    for label, dividend, divisors in (("zero", 10, (0, Long(0), 0.0, -0.0, parse("-0.00"))),
                                      ("decimal_zero", parse("10.0"), (parse("0"), parse("-0.00"), 0))):
        projections = [project(result={"$mod": ["$v", zero]}) for zero in divisors]
        yield zero_rejections(run("modulus_" + label, documents([dividend]), projections))
    yield run("directed_invalid", documents(["text"]), [project(result={op: "$v"})
                                                       for op in ("$abs", "$ceil", "$floor")])


def clients():
    for name, rows, pipeline, rule in cases():
        c = Client("place_" + name)
        c.insert(rows, many=True)
        c.aggregate(pipeline, batchSize=7 if name == "fractions" else 5)
        c.find({}, sort={"_id": 1})
        h = c.finish()
        insert, query, read = h.steps
        expected = {**query.expect.fields, "rows": list(results(query.expect.fields["rows"]))}
        query = replace(query, expect=replace(query.expect, fields=expected))
        if name in ("lower", "widths"):
            query = round_types.monitored(query, rows)
        elif rule == "directed.infinite":
            query = round_types.monitored(query, rows, directed=True)
        yield replace(h, steps=(insert, query, read))
