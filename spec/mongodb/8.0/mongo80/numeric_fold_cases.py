"""Numerically equivalent partition keys and typed sums, averages and extrema."""

from dataclasses import replace

from .aggregate_cases import published, run
from .arithmetic_cases import MAX_DECIMAL, MAX_DOUBLE
from .array_cases import project
from .client import Client, ComparedCall
from .decimal128 import parse
from .numeric_order_cases import BIG, DOUBLE_NAN, documents
from .reductions import reduce_values
from .terms import Contains, Decimal128, DecimalResult, Long, OneOf, require, same_pattern
from .window_cases import ENGINES, controlled, ordered, stage


def keys():
    values = [24, 42.0, Long(24), parse("42.00"), 24.0, 42, parse("24"), Long(42),
              parse("5.01"), 5.01, parse("5.010"), Long(BIG), float(BIG), parse(str(BIG)),
              parse("0E+3"), -0.0, 0, False, None, DOUBLE_NAN, parse("NaN")]
    return [{"_id": i, "part": key, "v": i + 1} for i, key in enumerate(values)]


def grouped():
    return [{"$sort": {"_id": 1}}, {"$group": {"_id": "$part", "ids": {"$push": "$_id"},
                                                "n": {"$sum": 1}, "total": {"$sum": "$v"}}},
            {"$sort": {"_id": 1}}]


def partitioned():
    return ordered(stage({"n": {"$count": {}}, "total": {"$sum": "$v"},
                          "prefix": {"$sum": "$v", "window": {"documents": ["unbounded", "current"]}}},
                         {"_id": 1}))


def totals():
    return [[parse("-10.100"), parse("20.200")],
            [Long(10), Long(10), parse("10.000")],
            [2.5, parse("2.5")],
            [10, Long(10), 10.5, parse("9.6")],
            [parse("-1234567890.1234567889"), parse("-1234567890.1234567891")],
            [Long(1234567890123456788), Long(1234567890123456789), parse("1234567890123456790.037037036703702")],
            [1.0e22, parse("9999999999999999999999.9999999999")],
            [None, False, "ignored", [1000], parse("1.2"), parse("2.4")],
            [None, True, "1", [1]], [parse("2"), 0, 0],
            [Long(2**63 - 1), 1], [Long(2**63 - 1), Long(2**63 - 1)],
            [Long(-(2**63)), -1], [Long(-(2**63)), Long(-(2**63))]]


def by_group(groups):
    rows = []
    for k, values in enumerate(groups):
        for v in values:
            rows.append({"_id": len(rows), "part": k, "v": v})
    return rows


def accumulations():
    return [{"$group": {"_id": "$part", "total": {"$sum": "$v"}, "mean": {"$avg": "$v"}}},
            {"$sort": {"_id": 1}}]


def arithmetic():
    return project(total={"$sum": "$v"}, mean={"$avg": "$v"})


def extremes():
    return project(low={"$min": "$v"}, high={"$max": "$v"})


def overflow():
    return documents([[MAX_DOUBLE, MAX_DOUBLE], [-MAX_DOUBLE, -MAX_DOUBLE],
                      [parse(MAX_DECIMAL), parse(MAX_DECIMAL)], [parse("-" + MAX_DECIMAL), parse("-" + MAX_DECIMAL)]])


def sliding():
    inputs = [2**31 - 1, 1, 1.5, parse("8.25"), 4, Long(9), 2, 3, "skip", None,
              Long(-(2**63)), -1, 3, parse("0.125"), 1.25, 4]
    window = {"documents": [-1, 0]}
    return documents(inputs), ordered(stage({"total": {"$sum": "$v", "window": window},
                                            "mean": {"$avg": "$v", "window": window}}, {"_id": 1}, partition=False))


def cases():
    yield "classes", keys(), grouped(), "fold.groups"
    yield "partition", keys(), partitioned(), "fold.partition"
    yield "array", documents(totals()), arithmetic(), "fold.array"
    yield "accumulate", by_group(totals()), accumulations(), "fold.accumulate"
    yield "overflow", overflow(), project(total={"$sum": "$v"}), "fold.overflow"
    limits = [[0.1, parse("0.10")], [0.3, parse("0.3000")], [parse("5.01"), 5.01],
              [Long(BIG), float(BIG)], [None, parse("0E+3")]]
    yield "extrema", documents(limits), extremes(), "fold.extrema"
    rows, pipeline = sliding()
    yield "sliding", rows, pipeline, "fold.sliding"
    yield "narrow", documents([Long(9), 4, Long(7), Long(-7), 10, Long(2**31), 1]), pipeline, "fold.sliding"
    yield "lower", documents([Long(-(2**63)), -1, 5]), pipeline, "fold.sliding"
    for name, previous in (("double", 1.25), ("decimal", parse("1.25"))):
        values = [previous, None, None, Long(-(2**63)), -1, 5]
        yield "past_" + name, documents(values), pipeline, "fold.sliding"
    yield "after", rows, [*pipeline, {"$match": {"_id": {"$gte": 12}}}], "fold.after"


def observations(rows, inputs, rule):
    require(type(rows) is list, "explicit result order")
    output = []
    for row in rows:
        result = dict(row)
        if rule == "fold.groups":
            # The label is a group key. The release test does not pick a
            # particular width among equivalent inputs. Preserve all row IDs.
            options = []
            for index in row["ids"]:
                item = inputs[index]["part"]
                if not any(same_pattern(item, previous) for previous in options):
                    options.append(item)
            result["_id"] = OneOf(tuple(options)) if len(options) > 1 else options[0]
        for field in ("total", "mean"):
            if type(row.get(field)) is Decimal128:
                result[field] = DecimalResult(row[field])
        output.append(result)
    return output


def promoted(inputs):
    """Independently apply the manual's widest-operand rule to each frame."""
    result = []
    for i, row in enumerate(inputs):
        values = [item["v"] for item in inputs[max(0, i - 1):i + 1]]
        result.append({**row, "total": reduce_values("$sum", values), "mean": reduce_values("$avg", values)})
    return observations(result, inputs, "fold.sliding")


def histories():
    for name, rows, pipeline, rule in cases():
        h = run("fold_" + name, rows, [pipeline])
        insert, query, read = h.steps
        cursor = query.expect.fields["cursor"]
        array = observations(cursor.fields["firstBatch"], rows, rule)
        cursor = replace(cursor, fields={**cursor.fields, "firstBatch": array})
        predicate = replace(query.expect, fields={**query.expect.fields, "cursor": cursor})
        h = replace(h, steps=(insert, replace(query, expect=predicate, rules=(*query.rules, rule)), read))
        if rule == "fold.sliding":
            h = published(h, "window.promoted_size", promoted(rows))
        yield h


def controls():
    for h in histories():
        if h.name.removeprefix("aggregate-fold_") in ("lower", "sliding", "past_double", "past_decimal"):
            for mode in ENGINES:
                yield controlled(replace(h, name=h.name + "_" + mode), mode)


def clients():
    for name, rows, pipeline, rule in cases():
        c = Client("fold_" + name)
        c.insert(rows, many=True)
        c.aggregate(pipeline, **({"batchSize": 5} if name in ("sliding", "narrow") else {}))
        c.find({}, sort={"_id": 1})
        h = c.finish()
        insert, query, read = h.steps
        array = observations(query.expect.fields["rows"], rows, rule)
        predicate = replace(query.expect, fields={**query.expect.fields, "rows": array})
        query = replace(query, expect=predicate)
        if rule == "fold.sliding":
            query = replace(query, rules=(*query.rules, "client.removable_size"))
            query = ComparedCall.alongside(query, "client.promoted_size", Contains({"rows": promoted(rows)}))
        yield replace(h, steps=(insert, query, read))
