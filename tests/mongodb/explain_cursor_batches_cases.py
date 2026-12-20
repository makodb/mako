"""Cursor batch growth, byte limits and partial consumption by residual stages."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import SORT, SKIP, BY_ID, plans
from explain_aggregate_stages_cases import SET
from explain_count_cases import INDEX
from explain_group_distinct_cases import FIRST, IDENTIFIER
from explain_group_stages_cases import GROUP
from explain_lookup_cases import lookup, normalize

DB = "explain_cursor_batches"
REDACT = {"$redact": "$$KEEP"}
EXPAND = {"$unwind": "$values"}
MATCH = {"$match": {"k": {"$gte": 15, "$lt": 199}}}
BY_KEY = {"$sort": {"k": 1}}
FAR = {"$match": {"k": 2}}
SKIP31 = {"$skip": 31}
SIZES = [1, 31, 32, 33, 95, 96, 97, 223, 224, 225, 256]
PRE = [[], [SORT], [BY_ID], [SKIP], [BY_KEY], [MATCH], [MATCH, BY_KEY], [MATCH, BY_ID],
       [MATCH, SORT], [SET], [SORT, {"$limit": 180}], [{"$limit": 190}]]
ROOT = {"$group": {"_id": "$k", "r": {"$first": "$$ROOT"}}}
DOCS = [{"_id": (i * 73) % 257, "k": i % 233, "n": i, "values": [i, i + 1]} for i in range(257)]


def specs(wide, foreign):
    limits = [1, 33, 97] if wide else SIZES
    for i, before in enumerate(PRE):
        for j, stages in enumerate([[REDACT], [EXPAND], [REDACT, SKIP31], [EXPAND, FAR]]):
            for n in limits:
                yield f"scan-{i}-{j}-{n}", [*before, *stages, {"$limit": n}], {}
    if wide:
        return
    for i, prefix in enumerate([
        [GROUP], [FIRST], [ROOT], [IDENTIFIER], [lookup(foreign)], [lookup("missing")],
        [lookup(foreign, [])], [MATCH, FIRST], [MATCH, GROUP], [MATCH, BY_ID, lookup("missing")],
    ]):
        for j, extra in enumerate([[], [REDACT], [REDACT, SKIP31]]):
            for n in [1, 32, 33, 97, 225]:
                yield f"stage-{i}-{j}-{n}", [*prefix, *extra, {"$limit": n}], {}


def setup(name, indexed, wide, foreign):
    yield {"insert": name, "documents": DOCS}
    if indexed:
        yield {"createIndexes": name, "indexes": [INDEX]}
    if wide:
        yield {"update": name, "updates": [{"q": {}, "u": {"$set": {"payload": "v" * 74000}},
                                           "multi": True}]}
    else:
        yield {"insert": foreign, "documents": [{"_id": i, "k": i} for i in range(9)]}


def cases():
    for i, (indexed, wide) in enumerate([(False, False), (True, False), (False, True)]):
        name, foreign = f"rows{i}", f"other{i}"
        changes = list(setup(name, indexed, wide, foreign))
        for label, body in plans(name, specs(wide, foreign)):
            yield label, changes, body
            changes = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_cursor_batches_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
