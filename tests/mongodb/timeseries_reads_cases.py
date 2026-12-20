"""Default indexes, locale overrides and raw bulk writes on time-series namespaces."""
from bson import BSON

from aggregation_replay import aggregate, capture_commands, capture_pipeline, capture_wire, compare_pipeline
from timeseries_catalog_cases import BUCKET, META, SIMPLE, STRICT, WEAK
from timeseries_measurements_cases import LOGICAL, START, reading
from transaction_generic_wire_cases import frame

DB = "timeseries_reads"
HINTS = ["site_1_at_1", {"site": 1, "at": 1}, {"$natural": 1}, {"$natural": -1}, "_id_"]
LOCALES = [{}, {"collation": WEAK}, {"collation": SIMPLE}, {"collation": {"locale": "fr"}}]


def options():
    yield from ({"hint": hint} for hint in HINTS)
    yield from ({"hint": hint} for hint in [
        {"_id": 1}, {"site": 1}, {"at": 1}, {"site": 1, "at": -1}, "missing",
        {"meta": 1, "control.min.at": 1, "control.max.at": 1},
    ])
    yield from [{"min": {"i": 1}}, {"max": {"i": 1}}, {"tailable": True}, {"returnKey": True},
                {"showRecordId": True}, {"noCursorTimeout": True}, {"allowPartialResults": True},
                {"singleBatch": True}, {"singleBatch": True, "limit": 1}, {"sort": {"$natural": -1}}]


def reads(name):
    for i, opts in enumerate(options()):
        yield f"{name}-find-{i}", {"find": name, "projection": {"_id": 1}, "batchSize": 1, **opts}, []
        if "hint" in opts:
            yield f"{name}-agg-{i}", aggregate([{"$project": {"_id": 1}}], 1, name, **opts), []
    for i, locale in enumerate(LOCALES):
        for j, hint in enumerate([{}, *({"hint": key} for key in HINTS)]):
            for k, predicate in enumerate([{"site": "a"}, {"v": "a"}, {"site": {"$in": ["b", "A"]}},
                                           {"site": {"$gte": "a"}, "i": {"$gt": 0}}]):
                label = f"{name}-{i}-{j}-{k}"
                opts = {**locale, **hint, **(STRICT if (i + j + k) % 3 == 0 else {})}
                yield label + "-find", {"find": name, "projection": {"_id": 1}, "sort": {"i": -1},
                                        "batchSize": k % 3, "filter": predicate, **opts}, []
                pipeline = [{"$match": predicate}, {"$sort": {"site": 1, "i": 1}}, LOGICAL]
                yield label + "-aggregate", aggregate(pipeline, (j + 1) % 3, name, **opts), []
        for k, pipe in enumerate([
            [{"$lookup": {"from": name, "localField": "s", "foreignField": "site", "as": "found"}},
             {"$project": {"_id": 0, "n": {"$size": "$found"}}}],
            [{"$unionWith": {"coll": name, "pipeline": [{"$match": {"site": "a"}}]}}, {"$count": "n"}],
        ]):
            yield f"{name}-other-{i}-{k}", aggregate(pipe, 1, "leading", **locale), []


def singles(name):
    for i, locale in enumerate(LOCALES):
        for j, hint in enumerate([{}, *({"hint": key} for key in HINTS)]):
            opts = {**locale, **hint}
            yield f"{name}-count-{i}-{j}", [], {"count": name, "query": {"site": "b"}, **opts}
            yield f"{name}-distinct-{i}-{j}", [], {"distinct": name, "query": {"i": 2}, "key": "v", **opts}
        other = name + "_v" + str(i)
        yield f"{name}-ddl-{i}", [], {"create": other, "viewOn": name, "pipeline": [], **locale}


def wire(name):
    for i, docs in enumerate([
        [reading(9), reading(9)], [reading(2), {"at": 2}, reading(7)],
        [{"at": START}, {"_id": [4], "at": START}, {"_id": None}],
        [{"at": None}, {"at": START, "_id": 10}],
    ]):
        for ordered in [False, True]:
            for errors in [False, True]:
                command = {"bulkWrite": 1, "nsInfo": [{"ns": f"{DB}.{name}"}],
                           "ops": [{"insert": 0, "document": doc} for doc in docs],
                           "ordered": ordered, "errorsOnly": errors, "$db": "admin"}
                yield f"{name}-bulk-{i}-{ordered}-{errors}", frame(BSON.encode(command))


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = capture_commands(address, client, DB, [
                ("primary", [], {"insert": "leading", "documents": [{"_id": 1, "s": "a"}]}),
            ])
            for i, defaults in enumerate([{}, {"collation": WEAK}]):
                name = f"meter{i}"
                docs = [reading(j, 4 + j, site=site, v=site)
                        for j, site in enumerate(["B", "A", "a", "b", "B", "a"])]
                setup = [{"create": name, "timeseries": META, **defaults},
                         {"insert": name, "documents": docs}]
                records += capture_pipeline(address, client, DB, setup, reads(name))
                records += capture_commands(address, client, DB, singles(name))
                records += capture_wire(address, wire(name))
                records += capture_commands(address, client, DB, [
                    (name + "-count", [], {"count": name}),
                    (name + "-no-id", [], {"count": name, "query": {"_id": {"$exists": False}}}),
                    (name + "-bucket-count", [], {"count": BUCKET + name}),
                ])
            return records
        finally:
            conn.drop_database(DB)


def timeseries_reads_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
