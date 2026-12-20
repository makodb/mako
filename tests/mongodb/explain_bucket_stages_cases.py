"""Redaction, fixed and automatic buckets, sampling and composed pipelines."""
from bson import Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import PROJECT, LIMIT, SKIP, SORT, plans
from explain_aggregate_stages_cases import KEY_MATCH, SET, PRESERVE
from explain_count_cases import SCHEMAS, prepare
from explain_facets_cases import facet, normalize
from explain_group_stages_cases import COUNT, GROUP

DB = "explain_bucket_stages"
KEEP = {"$redact": "$$KEEP"}
PRUNE = {"$redact": "$$PRUNE"}
TREE = {"$redact": "$$DESCEND"}
REDACT = {"$redact": {"$cond": [{"$eq": ["$$CURRENT.k", 0]}, "$$PRUNE", "$$KEEP"]}}
ROOT = {"$redact": {"$cond": [{"$lt": ["$$ROOT.n", 5]}, "$$KEEP", "$$DESCEND"]}}
SAMPLE = {"$sample": {"size": 4}}
ZERO = {"$sample": {"size": 0}}
NAMED = {"minimum": {"$min": "$n"}, "values": {"$push": "$k"}, "n": {"$count": {}}}
FIXED = {"$bucket": {"groupBy": "$n", "boundaries": [0, 4, 10, 20]}}
BANDS = {"$bucket": {"groupBy": "$n", "boundaries": [4, 8, 12], "default": 30, "output": NAMED}}


def auto(key="$n", count=4, **opts):
    return {"$bucketAuto": {"groupBy": key, "buckets": count, **opts}}


def specs():
    for i, item in enumerate([
        KEEP, PRUNE, TREE, REDACT, ROOT, {"$redact": {"$cond": [True, "$$KEEP", "$$PRUNE"]}},
        {"$redact": {"$literal": "keep"}}, {"$redact": {"$cond": [{"$eq": ["$n", 1]}, 0, "$$KEEP"]}},
        auto(), auto("$k", Int64(3)), auto(output=NAMED), auto(count=40),
        auto({"$add": ["$n", 2]}, 3.0, granularity="R5"),
        auto(output={"chosen": {"$firstN": {"input": "$n", "n": 2}}}),
        auto(granularity="POWERSOF2"), auto("$absent"), auto("$x"),
        FIXED, BANDS, SAMPLE, ZERO, {"$sample": {"size": 200}},
    ]):
        for j, start in enumerate([[], [KEY_MATCH], [SORT], [SKIP, LIMIT], [SET], [PRESERVE], [PROJECT]]):
            yield f"source-{i}-{j}", [*start, item], {}
        for j, tail in enumerate([[LIMIT], [SKIP, LIMIT], [COUNT], [SET]]):
            yield f"tail-{i}-{j}", [item, *tail], {}
    for i, item in enumerate([REDACT, PRUNE, auto(), FIXED, BANDS, SAMPLE]):
        yield f"facet-{i}", [facet([item, COUNT], [LIMIT])], {}
    for i, tail in enumerate([[KEY_MATCH], [SORT, LIMIT], [GROUP], [auto()], [FIXED],
                              [TREE, PRUNE], [REDACT, COUNT], [PRESERVE, COUNT]]):
        yield f"prune-{i}", [REDACT, *tail], {}


def cases():
    for schema in SCHEMAS:
        setup = list(prepare(*schema)) or [{"create": "anchor"}]
        for label, body in plans(schema[0], specs()):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_bucket_stages_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
