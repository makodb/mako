"""Rows, metadata and cursor boundaries across a text and index union."""
from aggregation_replay import aggregate, capture_pipeline, compare_pipeline
from explain_text_or_cases import FILTERS, either
from text_aggregate_cases import DOCS, ID, ORDER, SHOW
from text_indexes_cases import index
from text_query_cases import BY_ID, MATCH, RANK, SCORED, find, query

DB = "text_or_results"
PREDICATES = [
    *FILTERS,
    either({"_id": 0}, query('"blue sky"')),
    either({"_id": 3}, query("blue -sky")),
    either({"_id": 0}, {**MATCH, "tag": 1}),
    either({"tag": 1}, query('"blue sky"')),
    either({"tag": 0}, {**MATCH, "tag": 1}),
    {"$or": [MATCH, {"_id": 11}, {"tag": 1}, {"_id": 4}]},
]


def cases(name):
    for i, predicate in enumerate(PREDICATES):
        first = {"$match": predicate}
        for batch in [0, 1, 4]:
            for j, options in enumerate([
                {"projection": BY_ID}, {"sort": BY_ID, "projection": SCORED},
                {"sort": RANK, "projection": SCORED}, {"sort": BY_ID, "returnKey": True},
                {"sort": RANK, "skip": 1, "limit": 4, "projection": SCORED},
            ]):
                label = f"{name}-find-{i}-{j}-{batch}"
                yield label, find(name, predicate, batchSize=batch, **options), []
            for j, tail in enumerate([
                [ID, SHOW], [ORDER, SHOW], [SHOW, ID], [{"$project": BY_ID}],
                [ORDER, {"$skip": 1}, {"$limit": 4}, SHOW], [{"$count": "n"}],
            ]):
                label = f"{name}-agg-{i}-{j}-{batch}"
                yield label, aggregate([first, *tail], batch, source=name), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = []
            for name in ("books", "keyed"):
                setup = [{"insert": name, "documents": DOCS}, index(name)]
                if name == "keyed":
                    setup.append({"createIndexes": name, "indexes": [{"name": "tag_1", "key": {"tag": 1}}]})
                records.extend(capture_pipeline(address, client, DB, setup, cases(name)))
            return records
        finally:
            conn.drop_database(DB)


def text_or_results_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
