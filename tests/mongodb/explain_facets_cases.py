"""Measure each consumer of a shared facet input independently."""
from bson import Int64
from aggregation_replay import capture_commands, compare_pipeline
from explain_count_cases import SCHEMAS, prepare
from explain_aggregate_cases import plans, LIMIT, SKIP, PROJECT, SORT, KEY, ID, BY_KEY
from explain_aggregate_stages_cases import ADD, SET, UNWIND, PRESERVE, KEY_MATCH, COMPUTE
from explain_group_stages_cases import COUNT, GROUP, FREQUENCY, BASIC, DATA, measured
from explain_groups_cases import normalize as grouped

DB = "explain_facets"


def normalize(db, command, reply):
    for outer in reply.get("stages", []):
        if "$facet" not in outer:
            continue
        for branch in outer["$facet"].values():
            assert branch[0]["$internalFacetTeeConsumer"] == {}
            for stage in branch:
                assert ("nReturned" in stage) == ("nReturned" in outer)
                if "nReturned" in stage:
                    assert isinstance(stage["nReturned"], Int64)
                    assert isinstance(stage.pop("executionTimeMillisEstimate"), Int64)
                    if "$sort" in stage:
                        assert stage.pop("totalDataSizeSortedBytesEstimate") >= 0
                        assert stage.pop("spilledDataStorageSize") >= 0
                    if "$group" in stage:
                        measured(stage)
    grouped(db, command, reply)


def facet(*branches):
    return {"$facet": {f"b{i}": pipe for i, pipe in enumerate(branches)}}


FACETS = [
    facet([]), facet([], [LIMIT]), facet([LIMIT], [SKIP], [KEY_MATCH, PROJECT, LIMIT]),
    facet([KEY], [PROJECT]), facet([ID], [KEY]), facet([COUNT]), facet([COUNT], [GROUP]),
    facet([KEY_MATCH, COUNT], [GROUP, LIMIT], [FREQUENCY]),
    facet([KEY_MATCH, PROJECT, LIMIT], [SORT, SKIP, LIMIT, COMPUTE]),
    facet([SORT, LIMIT], [BY_KEY, SKIP, LIMIT], [KEY_MATCH, SORT]),
    facet([SET, LIMIT], [ADD, PROJECT, LIMIT], [{"$unset": "n"}]),
    facet([UNWIND], [PRESERVE], [PRESERVE, SKIP, LIMIT]),
    facet([GROUP, COUNT], [BASIC, PROJECT]), facet([FREQUENCY, LIMIT], [ID]),
    facet([KEY, LIMIT], [COUNT, SKIP], [SET, KEY_MATCH, SORT, LIMIT]),
    facet([{"$sample": {"size": 2}}], [COUNT]), facet([{"$sample": {"size": 0}}], [LIMIT]),
]


def specs(prefixes, tails=True):
    for i, before in enumerate(prefixes):
        for j, stage in enumerate(FACETS):
            yield f"branches-{i}-{j}", [*before, stage], {}
    if not tails:
        return
    for i, last in enumerate([LIMIT, SKIP, {"$unwind": "$b0"}, COUNT, facet([COUNT], []), PROJECT]):
        for j, first in enumerate([FACETS[0], FACETS[2], FACETS[5], FACETS[10], FACETS[11]]):
            yield f"tail-{i}-{j}", [first, last], {}


def cases():
    # Collectionless branches require a literal producer.
    setup = [{"dropDatabase": 1}]
    for label, body in plans(1, specs([[{"$documents": d}] for d in [DATA, [], DATA[:1]]], tails=False)):
        yield label, setup, body
        setup = []
    for schema in SCHEMAS:
        setup = list(prepare(*schema)) or [{"dropDatabase": 1}]
        for label, body in plans(schema[0], specs([
            [], [LIMIT], [KEY_MATCH], [SORT, LIMIT], [BY_KEY, SKIP, LIMIT], [PROJECT],
            [SET], [GROUP], [UNWIND], [{"$match": {"_id": 6}}],
        ])):
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_facets_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
