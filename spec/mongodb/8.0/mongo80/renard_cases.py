"""Historical R80 additions under the manual's repeating 10.3 endpoint."""

from dataclasses import replace

from . import stable_client
from .aggregate_cases import run
from .bucket_cases import auto, records
from .client import Client, ComparedCall
from .granularity import R80_ADDITIONS, SERIES
from .terms import Number, SourceReview, require


PREFIX = "r80_table_"
# The revisions have the same R40 column and differ at one additional
# member. tests/mongodb/contract/renard_tables.py checks both complete
# columns against the pinned revisions independently of target execution.
AUGUST_2024 = (*R80_ADDITIONS[:30], 575, *R80_ADDITIONS[31:])
DECEMBER_2026 = R80_ADDITIONS


def candidates():
    # Include both sides of each exact member from either table. Use a
    # common scale on which even the adjoining decades are integral.
    values = sorted(set(AUGUST_2024) | set(DECEMBER_2026))
    for shift, label in ((-1, "below"), (0, "exact"), (1, "above")):
        yield label, [10 * k + shift for k in values]
    yield "shared", [10 * k for k in SERIES["R40"]]
    full = [10 * k for k in SERIES["R80"]] + [10000]
    mid = [(a + b) // 2 for a, b in zip(full, full[1:])]
    yield "first", mid[:40]
    yield "second", mid[40:]


def interval(table, key):
    require(table in (AUGUST_2024, DECEMBER_2026) and type(key) is int and 1000 <= key < 10000,
            "one R80 additions decade")
    edges = [table[-1], *(k * 10 for k in table), table[0] * 100]
    return max(e for e in edges if e < key), min(e for e in edges if e > key)


def prediction(key, index, table):
    low, high = interval(table, key)
    return [{"_id": {"min": Number(low), "max": Number(high)}, "count": 1, "members": [index]}]


def evaluate(step, key, index, *, driver):
    """The two readings differ only in the predicted interval."""
    def reply(table):
        fields = step.expect.fields
        rows = prediction(key, index, table)
        if driver:
            return replace(step.expect, fields={**fields, "rows": rows})
        cursor = fields["cursor"]
        updated = replace(cursor, fields={**cursor.fields, "firstBatch": rows})
        return replace(step.expect, fields={**fields, "cursor": updated})

    rule = "client.bucket_" if driver else "bucket."
    retained = tuple(k for k in step.rules if k != "bucket.series")
    original = replace(step, rules=(*retained, rule + "r80_archive"), expect=reply(AUGUST_2024))
    if interval(AUGUST_2024, key) == interval(DECEMBER_2026, key):
        return original
    alternate = reply(DECEMBER_2026)
    if driver:
        events = stable_client.annotate(step, None).expect.fields["events"]
        alternate = replace(alternate, fields={**alternate.fields, "events": events})
        return ComparedCall.alongside(original, rule + "r80_revision", alternate)
    return replace(original, review=SourceReview(rule + "r80_revision", alternate))


def trial(label, keys, *, driver):
    inputs = records(*keys)
    name = PREFIX + label
    output = {"members": {"$push": "$_id"}, "count": {"$sum": 1}}
    paths = [[{"$match": {"_id": i}}, auto(1, granularity="R80", output=output)] for i in range(len(keys))]
    if driver:
        client = Client(name)
        client.insert(inputs, many=True)
        for i, pipeline in enumerate(paths):
            client.aggregate(pipeline)
            client.calls[-1] = evaluate(client.calls[-1], keys[i], i, driver=True)
        client.find({}, sort={"_id": 1})
        return client.finish()
    plan = run(name, inputs, paths)
    steps = [evaluate(s, keys[i], i, driver=False) for i, s in enumerate(plan.steps[1:-1])]
    return replace(plan, steps=(plan.steps[0], *steps, plan.steps[-1]))


def histories():
    for label, keys in candidates():
        yield trial(label, keys, driver=False)


def clients():
    for label, keys in candidates():
        yield trial(label, keys, driver=True)
