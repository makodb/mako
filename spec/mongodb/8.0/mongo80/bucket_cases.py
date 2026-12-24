"""Partition endpoint, cardinality, accumulator and failure witnesses."""

from dataclasses import replace
from math import inf, nan

from .aggregate_cases import compare_aggregate, compared_projection, published, run
from .buckets import PREFERRED, partition
from .client import Client, ComparedCall
from .decimal128 import parse
from .granularity import BINARY, GEOMETRIC, R80_ADDITIONS, SERIES, integral_edge, parts
from .terms import Bag, Long, Number, OneOf, PreferredPartition, SourceReview, require, same_pattern


def samples():
    return [{"_id": i, "v": v} for i, v in enumerate((10, 0, 11, 5, -1, 4, 9, 20))]


def fixed(edges, **options):
    return {"$bucket": {"groupBy": "$v", "boundaries": edges, **options}}


def auto(n, key="$v", **options):
    return {"$bucketAuto": {"groupBy": key, "buckets": n, **options}}


def folded():
    return [{"$sort": {"_id": 1}}, fixed([0, 5, 10, 20], default=20,
            output={"total": {"$sum": "$v"}, "members": {"$push": "$_id"}})]


def records(*keys):
    return [{"_id": i, "v": key} for i, key in enumerate(keys)]


def incoming(n, direction=1):
    output = {"members": {"$push": "$_id"}, "first": {"$first": "$_id"}, "last": {"$last": "$_id"},
              "front": {"$firstN": {"input": "$_id", "n": 2}}, "back": {"$lastN": {"input": "$_id", "n": 2}},
              "winner": {"$mergeObjects": "$info"}}
    return [{"$sort": {"_id": direction}}, auto(n, output=output)]


def artwork():
    prices = ("199.99", "280.00", "76.04", "167.30", "483.00", "385.00", "159.00", "118.42")
    years = (1926, 1902, 1925, None, 1931, 1913, None, 1918)
    return [{"_id": i, "price": parse(price), **({"year": y} if y is not None else {})}
            for i, (price, y) in enumerate(zip(prices, years, strict=True), 1)]


# These interior values separate nominal series without tying a cut
# to the binary encoding of a decimal value.
INTERIOR = (1.376, 0.247, 0.291, 0.997, 4.18, 2.627, 1.787, 1.239, 9.191, 9.196, 7.875, 8.29)


def preferred_sets():
    for name in (*SERIES, BINARY):
        yield "preferred_" + name.replace("-", "_"), records(*INTERIOR), [
            [auto(4, granularity=name)], [auto(7, granularity=name)]]
    for label, n, data in (("first", 2, (24, 15, 30, 50, 1)),
                           ("remaining", 5, (24, 15, 30, 9, 3, 7, 101)),
                           ("absorb", 2, (0, 5, 10, 15, 30)),
                           ("all", 2, (0, 5, 10, 14, 15)),
                           ("equal", 2, (0, 5, 10, 16, 30)),
                           ("zero", 2, (0, 0, 0, 0)),
                           ("zeros", 2, (0, 0, 0, 1)),
                           ("infinity", 2, (inf, inf, inf, inf)),
                           ("most_infinite", 2, (1, inf, inf, inf)),
                           ("one_infinite", 2, (1, 1, 1, inf))):
        yield "renard_" + label, records(*data), [[auto(n, granularity="R5")]]
    yield "renard_tiny", records(2.0**-1074), [[auto(Long(8), granularity="R80")]]
    yield "preferred_binary_edges", records(0, 0, 1, 1, 2, 4, 8, 16), [
        [auto(Long(4), granularity=BINARY)], [auto(6, granularity=BINARY)]]
    for label, key in (("int", 2**30), ("long", Long(2**31)),
                       ("carry", Long(2**62 + 1)), ("double", 2.0**63)):
        yield "powers_" + label, records(key), [[auto(1, granularity=BINARY)]]
    yield "preferred_order", records(9, 0, 3, 5, 2, 1, 6, 4, 8), [
        [{"$sort": {"_id": -1}}, auto(3, granularity="1-2-5", output={"ids": {"$push": "$_id"}})]]


def cut(bound):
    # The first alternative is always the unscaled nominal value.
    if type(bound) is OneOf:
        bound = bound.choices[0]
    require(type(bound) is Number, "nominal decimal boundary")
    n = round(1000 * bound.value)
    require(n / 1000 == bound.value, "exact thousandth for this bounded test")
    return n


def precision(rows, answer):
    """The extra member-order cases have no keys within the error allowance."""
    require(type(answer) is Bag and len(answer.members) > 1, "multiple preferred intervals")
    cuts = []
    groups = []
    for spec in answer.members:
        low, high = (cut(spec["_id"][k]) for k in ("min", "max"))
        require(not cuts or cuts[-1] == low, "shared nominal boundary")
        if not cuts:
            cuts.append(low)
        cuts.append(high)
        require(spec["count"] == len(spec["members"]), "complete bucket members")
        groups.append(tuple(spec["members"]))
    require(all(not PreferredPartition.close(row["v"], n) for row in rows for n in cuts),
            "no member near a boundary")
    return PreferredPartition(tuple(cuts), tuple(groups))


def interior_paths(name):
    output = {"members": {"$push": "$_id"}, "count": {"$sum": 1}}
    return [[{"$sort": {"_id": -1}}, auto(n, granularity=name, output=output)] for n in (4, 7)]


def partition_controls():
    # Preserve membership while excluding boundary representations from the response.
    for name in SERIES:
        yield "members", name, records(*INTERIOR), [p + [{"$unset": "_id"}] for p in interior_paths(name)]
    # At this scale the selected cuts have coincident single- and double-rounding predictions.
    keys = [round(v * 10000) for v in INTERIOR]
    require(tuple(k / 10000 for k in keys) == INTERIOR, "decimal scaling is exact for this fixture")
    for name in SERIES:
        yield "scaled", name, records(*keys), interior_paths(name)

    # Probe all adjacent pairs, independently of bucket sizing or absorption.
    edges = [10 * v for v in SERIES["R80"]] + [10000]
    midpoints = [(a + b) // 2 for a, b in zip(edges, edges[1:])]
    yield "neighbors", "R80", records(*midpoints), [
        [{"$match": {"_id": i}}, auto(1, granularity="R80")] for i in range(len(midpoints))
    ]


def addition_rows(kind, rows, stages):
    """Use the R80 additions column as a separate repeating series."""
    if kind == "neighbors":
        match, stage = stages
        require(stage == auto(1, granularity="R80"), "one R80 interval")
        key = match["$match"]["_id"]
        selected, = (r for r in rows if r["_id"] == key)
        incoming = [selected]
    else:
        require(kind in ("precision", "scaled") and stages in interior_paths("R80"), "ordered R80 partition")
        incoming = sorted(rows, key=lambda r: -r["_id"])
    n = stages[-1]["$bucketAuto"]["buckets"]
    groups = parts([(r["v"], r) for r in incoming], n, "R80", set(), series={"R80": R80_ADDITIONS})
    if kind == "neighbors":
        (bounds, members), = groups
        return [{"_id": bounds, "count": len(members)}]
    batch = Bag([{"_id": bounds, "count": len(group), "members": [r["_id"] for r in group]}
                 for bounds, group in groups])
    return precision(rows, batch) if kind == "precision" else batch


def integer_units(name, partition):
    """The same intervals, counts and rows under one specific scaling order."""
    require(type(partition) is PreferredPartition and name != "R80", "ordinary precision control")
    cuts = []
    for cut_value in partition.cuts:
        # The cuts are thousandths. Recover the member without
        # converting the input or its nominal value through binary64.
        degree = len(str(cut_value)) - 4
        require(degree >= -1, "interior fixture")
        coefficient, remainder = divmod(cut_value, 10 ** (degree + 1))
        require(not remainder, "exact series member")
        cuts.append(Number(integral_edge(SERIES[name], coefficient, degree)))
    return Bag([{"_id": {"min": cuts[i], "max": cuts[i + 1]}, "count": len(group), "members": list(group)}
                for i, group in enumerate(partition.groups)])


def additional(step, name, kind, rows, *, driver):
    fields = step.expect.fields
    if name == "R80" and kind != "members":
        batch = addition_rows(kind, rows, step.request["pipeline"])
        rule = "additions_" + kind
    elif kind == "precision":
        original = fields["rows"] if driver else fields["cursor"].fields["firstBatch"]
        batch = integer_units(name, original)
        rule = "integer_scale"
    else:
        return step
    if driver:
        require(not same_pattern(fields["rows"], batch), "distinct C edge prediction")
        other = replace(step.expect, fields={**fields, "rows": batch})
        return ComparedCall.alongside(step, "client.bucket_" + rule, other)
    cursor = fields["cursor"]
    require(not same_pattern(cursor.fields["firstBatch"], batch), "distinct wire edge prediction")
    other = replace(cursor, fields={**cursor.fields, "firstBatch": batch})
    reply = replace(step.expect, fields={**fields, "cursor": other})
    return replace(step, review=SourceReview("bucket." + rule, reply))


def control_histories(*, driver):
    for kind, name, rows, paths in partition_controls():
        label = "bucket_" + kind + "_" + name.replace("-", "_")
        if driver:
            c = Client(label)
            c.insert(rows, many=True)
            for stages in paths:
                c.aggregate(stages)
                call = c.calls[-1]
                original = replace(call, rules=(*call.rules, "client.bucket_" + kind))
                c.calls[-1] = additional(original, name, kind, rows, driver=True)
            c.find({}, sort={"_id": 1})
            yield c.finish()
        else:
            h = run(label, rows, paths)
            steps = list(h.steps)
            for i, step in enumerate(steps[1:-1], 1):
                rules = tuple("bucket." + kind if k == "bucket.series" else k for k in step.rules)
                steps[i] = additional(replace(step, rules=rules), name, kind, rows, driver=False)
            yield replace(h, steps=tuple(steps))


def precision_histories(*, driver):
    """Additional controls with a unique input order and the published double tolerance."""
    for name in SERIES:
        label = "bucket_precision_" + name.replace("-", "_")
        rows = records(*INTERIOR)
        paths = interior_paths(name)
        if driver:
            c = Client(label)
            c.insert(rows, many=True)
            for stages in paths:
                c.aggregate(stages)
                call = c.calls[-1]
                old = call.expect.fields
                expect = replace(call.expect, fields={**old, "rows": precision(rows, old["rows"])})
                original = replace(call, rules=(*call.rules, "client.bucket_precision"), expect=expect)
                c.calls[-1] = additional(original, name, "precision", rows, driver=True)
            c.find({}, sort={"_id": 1})
            yield c.finish()
        else:
            history = run(label, rows, paths)
            steps = list(history.steps)
            for i in range(1, 1 + len(paths)):
                step = steps[i]
                old = step.expect.fields["cursor"]
                batch = precision(rows, old.fields["firstBatch"])
                cursor = replace(old, fields={**old.fields, "firstBatch": batch})
                expect = replace(step.expect, fields={**step.expect.fields, "cursor": cursor})
                rules = tuple("bucket.precision" if key == "bucket.series" else key for key in step.rules)
                original = replace(step, rules=rules, expect=expect)
                steps[i] = additional(original, name, "precision", rows, driver=False)
            yield replace(history, steps=tuple(steps))


def by_formula(rows, stages):
    """Only score a second reading for distinct predictions on whole results."""
    if len(stages) != 1 or "$bucketAuto" not in stages[0]:
        return None
    spec = stages[0]["$bucketAuto"]
    name = spec.get("granularity")
    if (name not in SERIES or SERIES[name] == GEOMETRIC[name] or spec["groupBy"] != "$v"
            or "output" in spec):
        return None

    def result(series):
        groups = parts([(r["v"], r) for r in rows], spec["buckets"], name, set(), series=series)
        answers = [{"_id": bounds, "count": len(members)} for bounds, members in groups]
        return answers if len(answers) <= 1 else Bag(answers)

    formula = result(GEOMETRIC)
    return None if same_pattern(formula, result(SERIES)) else formula


def preferred_trials(*, driver):
    from .operator_trials import Subject, calculated

    for label, bad, rule in (("text", "text", "numeric"), ("negative", -1, "negative"), ("nan", nan, "nan")):
        rows = [{"_id": i, "valid": v, "v": v if i != 1 else bad} for i, v in enumerate((0, 2, 1, 1))]
        target = Subject("pipeline", "$bucketAuto", "series_" + label)
        yield calculated(target, rows, [auto(2, "$valid", granularity="R5")], [auto(2, granularity="R5")],
                         "bucket." + rule, driver=driver)
    target = Subject("pipeline", "$bucketAuto", "series_infinite")
    control = auto(2, {"$add": [1.0, 1.0]}, granularity=BINARY)
    invalid = auto(2, {"$add": [1e308, 1e308]}, granularity=BINARY)
    yield calculated(target, records(1), [control], [invalid], "bucket.binary_infinite", driver=driver)


def automatic_sets():
    yield from preferred_sets()
    yield "auto_width", records(2, 4, 1, 7, 0, 5, 3, 6), [
        [auto(3)], [auto(3, {"$add": ["$v", 1]})], [auto(5)], [auto(6)]]
    yield "auto_remainder", records(*reversed(range(7))), [[auto(3)], [auto(5)], [auto(2)]]
    yield "auto_many_last", records(2, 0, 2, 2, 1, 2, 2), [[auto(3)], [auto(2)]]
    yield "auto_one_part", records(2, 2, 0, 2, 2, 2, 1, 2), [[auto(3)], [auto(4)]]
    yield "auto_many_first", records(1, 1, 1, 2, 1), [[auto(2)], [auto(6)]]
    yield "auto_canonical", records("a", 1, "b", 2, 0.0), [[auto(2)], [auto(4)]]
    yield "auto_documents", records({"z": 1}, {"a": 2}, {"a": 1, "b": 0}, {}, {"a": 1}, {"a": "0"}), [
        [auto(3)], [auto(4)]]
    yield "auto_lists", records([2, 4], [0], [5, 6], [2, 4], [7], [1, 2]), [[auto(3)], [auto(4)]]
    stream = records(9, 0, 5, 2, 7, 2, 6, 3, 4, 8)
    for row in stream:
        row["info"] = {"last": row["_id"], "nested": {str(row["_id"]): 1}}
    yield "auto_incoming", stream, [incoming(1), incoming(2), incoming(2, -1), incoming(3, -1)]
    price = auto(4, "$price")
    year = auto(3, "$year", output={"count": {"$sum": 1}, "years": {"$push": "$year"}})
    yield "auto_artwork", artwork(), [
        [price], [{"$sort": {"_id": 1}}, {"$facet": {"year": [year], "price": [price]}}],
        [{"$sort": {"_id": -1}}, year]]
    sparse = [{"_id": 0, "v": None}, {"_id": 1}, {"_id": 2, "v": 5}, {"_id": 3, "v": 8}]
    yield "auto_missing", sparse, [
        [{"$sort": {"_id": 1}}, auto(2, output={"members": {"$push": "$v"}, "n": {"$sum": 1}})],
        [auto(3, "$absent")]]


def array_comparison(*, driver):
    # The lowest element can occur after the first element. Distinguish
    # the two orderings without introducing an ambiguous minimum tie.
    rows = records([7, 0], [1, 6], [5, 2], [3, 4], [8, 9], [10, 11])
    stages = [auto(3)]
    parts = partition([(r["v"], r) for r in rows], 3, set(), array_sort=True)
    alternate = Bag([{"_id": bounds, "count": len(members)} for bounds, members in parts])
    if driver:
        return compared_projection("auto_array_order", rows, stages, alternate,
                                   "client.bucket_arrays", "client.bucket_element")
    return published(run("auto_array_order", rows, [stages]), "bucket.element", alternate)


def histories():
    yield from control_histories(driver=False)
    yield from precision_histories(driver=False)
    yield array_comparison(driver=False)
    for name, rows, pipelines in automatic_sets():
        history = run(name, rows, pipelines)
        for i, stages in enumerate(pipelines, 1):
            alternate = by_formula(rows, stages)
            if alternate is not None:
                history = published(history, "bucket.root_series", alternate, index=i)
        yield history
    yield run("fixed_buckets", samples(), [
        [fixed([-2, 0, 5, 10, 20, 21, 50])],
        [fixed([-2, Long(0), 5.0, 10, 21])],
        [fixed([0, 5, 10, 20], default="other")],
        [fixed([0, 5, 10, 20], default=-10, output={"n": {"$count": {}}, "minimum": {"$min": "$v"}})],
        folded(),
        [fixed([-2, 0, 5, 10, 20, 21]), {"$sort": {"_id": 1}}, {"$limit": 3}],
        [{"$match": {"_id": 101}}, fixed([0, 1], default="other")],
    ])
    mixed = [{"_id": 1, "v": 1}, {"_id": 2, "v": "a"}, {"_id": 3, "v": "z"},
             {"_id": 4, "v": None}, {"_id": 5}]
    yield run("bucket_types", mixed, [
        [fixed([0, 1, 2], default="other")], [fixed(["a", "f", "z"], default=0)],
        [fixed(["a", "f", "z"], default="z")], [fixed([0, 1, 2])],
    ])
    yield run("bad_buckets", samples(), [
        [fixed([0])], [fixed([0, 10, 5])], [fixed([0, 5, 5, 10])],
        [fixed([0, "z"])], [fixed([0, 5, 10], default=5)],
        [fixed([-1, 0, 10, 20])], [auto(0)], [auto(-1)],
    ])
    yield run("auto_nonnumeric", [{"_id": 1, "v": "one"}], [[auto(1, granularity="R20")]])
    yield run("auto_buckets", samples(), [
        [auto(1)], [auto(2)], [auto(4, output={"n": {"$sum": 1}, "maximum": {"$max": "$v"}})],
        [auto(10)], [{"$match": {"_id": 100}}, auto(3)],
        [{"$facet": {"chosen": [fixed([-2, 5, 21])], "automatic": [auto(2)]}}],
    ])
    yield run("tied_buckets", [{"_id": i, "v": key} for i, key in enumerate((1, 2, 2, 1))], [
        [auto(2)], [{"$match": {"v": 1}}, auto(5)],
    ])
    yield run("granularity", [{"_id": i} for i in range(100)],
              [[auto(5, "$_id")]] + [[auto(5, "$_id", granularity=g)] for g in PREFERRED])


def clients():
    yield from control_histories(driver=True)
    yield from precision_histories(driver=True)
    yield array_comparison(driver=True)
    for name, rows, pipelines in automatic_sets():
        c = Client(name)
        c.insert(rows, many=True)
        for stages in pipelines:
            c.aggregate(stages)
            alternate = by_formula(rows, stages)
            if alternate is not None:
                compare_aggregate(c, alternate, "client.bucket_series", "client.bucket_root_series")
        c.find({}, sort={"_id": 1})
        yield c.finish()
    c = Client("buckets")
    c.insert(samples(), many=True)
    c.aggregate(folded())
    c.aggregate([auto(2, output={"low": {"$min": "$v"}, "n": {"$count": {}}})], wrapped=True)
    c.aggregate([fixed([-2, 0, 5, 10, 20, 21]), {"$sort": {"_id": 1}}], batchSize=2)
    c.find({}, sort={"_id": 1})
    yield c.finish()
