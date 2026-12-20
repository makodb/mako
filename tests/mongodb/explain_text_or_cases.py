"""Text disjunctions with primary or secondary scans, deduplication and fetches."""
from aggregation_replay import capture_commands, compare_pipeline
from explain_aggregate_cases import SKIP, LIMIT, plans
from explain_aggregate_text_cases import ADD, TITLE, TAG, GROUP, COUNT
from explain_aggregate_text_cases import normalize as aggregate_result
from text_aggregate_cases import ID, ORDER, SHOW, DOCS
from text_explain_cases import normalize as find_result
from text_indexes_cases import index
from text_query_cases import BY_ID, MATCH, RANK, SCORED, find, query

DB = "explain_text_or"


def either(other, text=MATCH, **outer):
    return {"$or": [text, other], **outer}


FILTERS = [
    either({"_id": 9}), either({"_id": 1}), either({"_id": 24}),
    either({"_id": {"$lt": 5}}), either({"_id": {"$in": [1, 9, 15]}}),
    either({"_id": 9}, query("blue sky")), either({"_id": 1}, query("the")),
    either({"_id": 9}, {**MATCH, "tag": 1}), either({"_id": 9}, tag=1),
    either({"_id": 9, "tag": 1}), either({"tag": 1}), either({"_id": 1}, query('"blue sky"')),
    {"$or": [{"_id": 1}, MATCH]}, {"$or": [{"_id": 1}, MATCH, {"_id": 9}]},
    either({"tag": 7}), either({"tag": {"$gte": 1}}),
    {"$or": [MATCH, {"_id": 9}, {"tag": 1}]}, either({"unknown": True}),
]


def specs(filters):
    for i, predicate in enumerate(filters):
        for j, tail in enumerate([
            [], [ID], [ORDER], [SKIP, LIMIT], [SHOW], [ORDER, LIMIT, SHOW], [TITLE],
            [GROUP], [COUNT], [ADD], [ID, LIMIT], [TAG], [ID, SHOW], [SKIP],
        ]):
            yield f"agg-{i}-{j}", [{"$match": predicate}, *tail], {}


def reads(name, filters):
    for i, predicate in enumerate(filters):
        for j, options in enumerate([
            {}, {"skip": 2}, {"limit": 3}, {"skip": 2, "limit": 3},
            {"sort": BY_ID}, {"sort": RANK}, {"sort": BY_ID, "limit": 3},
            {"projection": SCORED}, {"projection": BY_ID},
            {"sort": RANK, "projection": SCORED, "limit": 2},
            {"sort": {"tag": 1}}, {"returnKey": True},
            {"projection": {"title": 1}}, {"projection": BY_ID, "sort": BY_ID},
            {"projection": BY_ID, "skip": 2}, {"sort": BY_ID, "skip": 2},
        ]):
            for level in ["executionStats", "allPlansExecution" if j % 2 else "queryPlanner"]:
                yield f"{name}-find-{i}-{j}-{level}", {
                    "explain": find(name, predicate, **options), "verbosity": level,
                }


def normalize(db, command, reply):
    if "aggregate" not in command and "find" in command.get("explain", {}):
        find_result(db, command, reply)
    else:
        aggregate_result(db, command, reply)


def cases():
    for name, data, indexed in [
        ("books", DOCS, False), ("keyed", DOCS, True), ("empty", [], True),
        ("single", DOCS[:1], False),
    ]:
        setup = [{"insert": name, "documents": data}] if data else []
        setup.append(index(name))
        if indexed:
            setup.append({"createIndexes": name, "indexes": [{"name": "tag_1", "key": {"tag": 1}}]})
        filters = FILTERS if len(data) > 1 else FILTERS[:7] + FILTERS[9:12]
        for label, body in [*reads(name, filters), *plans(name, specs(filters))]:
            yield label, setup, body
            setup = []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            return capture_commands(address, client, DB, cases(), normalize, independent_setups=True)
        finally:
            conn.drop_database(DB)


def explain_text_or_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
