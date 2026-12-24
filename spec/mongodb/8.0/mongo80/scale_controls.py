"""Exercise every ordinary decimal coefficient at two consecutive scales."""

from dataclasses import replace

from . import bucket_cases as buckets, stable_client
from .aggregate_cases import run
from .client import Client, ComparedCall
from .granularity import SERIES
from .terms import PreferredPartition, SourceReview, require


PREFIX = "bucket_decade_"


def windows():
    # Limit each response to 32 buckets. The longest series has 192
    # intervals per decade. Each slice has its own ordinal namespace.
    for name, members in SERIES.items():
        if name == "R80":
            continue
        for multiplier in (1, 10):
            edges = [n * multiplier for n in members] + [1000 * multiplier]
            for i in range(0, len(members), 32):
                label = PREFIX + name.replace("-", "_") + "_" + str(multiplier) + "_" + str(i)
                yield label, name, tuple(edges[i:i + 33])


def fixture(name, cuts):
    require(3 <= len(cuts) <= 33, "two to 32 buckets")
    keys = []
    for a, b in zip(cuts, cuts[1:]):
        # Third points stay strictly farther than the published error
        # tolerance from either endpoint even for a 0.001 interval.
        keys.extend(((2 * a + b) / 3000, (a + 2 * b) / 3000))
    n = len(cuts) - 1
    output = {"members": {"$push": "$_id"}, "count": {"$sum": 1}}
    stages = [{"$sort": {"_id": -1}}, buckets.auto(n, granularity=name, output=output)]
    ordered = tuple((2 * i + 1, 2 * i) for i in range(n))
    return buckets.records(*keys), stages, PreferredPartition(cuts, ordered)


def trial(label, name, cuts, *, driver):
    rows, pipeline, primary = fixture(name, cuts)
    exact = buckets.integer_units(name, primary)
    if driver:
        client = Client(label)
        client.insert(rows, many=True)
        client.aggregate(pipeline)
        call = client.calls[-1]
        fields = call.expect.fields
        require(primary == buckets.precision(rows, fields["rows"]), "C partition agrees with the nominal table")
        expected = replace(call.expect, fields={**fields, "rows": primary})
        original = replace(call, rules=(*call.rules, "client.bucket_decade"), expect=expected)
        event = stable_client.annotate(call, None).expect.fields["events"]
        other = replace(call.expect, fields={**fields, "rows": exact, "events": event})
        client.calls[-1] = ComparedCall.alongside(original, "client.bucket_coefficient", other)
        client.find({}, sort={"_id": 1})
        return client.finish()
    plan = run(label, rows, [pipeline])
    seed, step, read = plan.steps
    old = step.expect.fields["cursor"]
    require(primary == buckets.precision(rows, old.fields["firstBatch"]), "wire partition agrees with the nominal table")

    def result(batch):
        cursor = replace(old, fields={**old.fields, "firstBatch": batch})
        return replace(step.expect, fields={**step.expect.fields, "cursor": cursor})

    rules = tuple("bucket.decade" if r == "bucket.series" else r for r in step.rules)
    review = SourceReview("bucket.coefficient", result(exact))
    middle = replace(step, rules=rules, expect=result(primary), review=review)
    return replace(plan, steps=(seed, middle, read))


def histories():
    for args in windows():
        yield trial(*args, driver=False)


def clients():
    for args in windows():
        yield trial(*args, driver=True)
