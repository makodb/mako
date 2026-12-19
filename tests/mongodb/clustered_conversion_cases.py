"""Clone and convert clustered collections while retaining the clustered key."""
from aggregation_replay import capture_commands, capture_pipeline, compare_pipeline, normalize_collection_uuids
from clustered_collections_cases import CLUSTER, NAMED
from clustered_reads_cases import INDEX, META
from collation_indexes_cases import WEAK
from collation_views_cases import locale
from validate_cases import normalize

DB = "clustered_conversion"


def views(name, phase):
    prefix = f"{name}-{phase}"
    yield prefix + "-options", {"listCollections": 1, "filter": {"name": name}}, []
    yield prefix + "-key", {"listIndexes": name}, []
    yield prefix + "-ids", {"find": name, "projection": META, "batchSize": 7}, []
    yield prefix + "-catalog", {"aggregate": name, "cursor": {}, "pipeline": [
        {"$listCatalog": {}}, {"$project": {"md.options.uuid": 0, "ident": 0, "idxIdent": 0}},
    ]}, []
    yield prefix + "-stats", {"aggregate": name, "cursor": {}, "pipeline": [
        {"$collStats": {"storageStats": {}}},
        {"$project": {f"storageStats.{f}": 1 for f in ["count", "nindexes", "max", "maxSize", "capped"]}},
    ]}, []


def operations(source, dest, size):
    yield f"clone-{source}", [], {"cloneCollectionAsCapped": source, "toCollection": dest, "size": size}
    yield f"convert-{source}", [], {"convertToCapped": source, "size": size}


def writes(name):
    for i, update in enumerate([{"cappedMax": 2}, {"expireAfterSeconds": 50},
                                {"expireAfterSeconds": "off"}, {"cappedSize": 1300}]):
        yield f"modify-{name}-{i}", [], {"collMod": name, **update}
    yield f"insert-{name}", [], {"insert": name, "documents": [{"_id": n} for n in [-1, 102, 103, 104, -2]]}
    yield f"delete-{name}", [], {"delete": name, "deletes": [{"q": {"_id": 103}, "limit": 1}]}
    yield f"validate-{name}", [], {"validate": name}


def capture(address, client):
    records = []
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            for i, spec in enumerate([CLUSTER, NAMED]):
                for j, size in enumerate([256, 4096, 5191, 8192]):
                    source, dest = f"s{i}{j}", f"d{i}{j}"
                    options = {"expireAfterSeconds": 123, **locale(WEAK)} if i else {}
                    docs = [{"_id": (13 * n) % 50, "pad": "x" * (220 if j != 1 else 33 + n * 14)}
                            for n in range(50)]
                    setup = [{"create": source, "clusteredIndex": spec, **options},
                             {"insert": source, "documents": docs},
                             {"createIndexes": source, "indexes": [INDEX]}]
                    records += capture_pipeline(address, client, DB, setup, views(source, "original"))
                    records += capture_commands(address, client, DB, operations(source, dest, size))
                    for name in [source, dest]:
                        records += capture_pipeline(address, client, DB, [], views(name, "converted"))
                        records += capture_commands(address, client, DB, writes(name), normalize=normalize)
                        records += capture_pipeline(address, client, DB, [], views(name, "modified"))
            return normalize_collection_uuids(records)
        finally:
            conn.drop_database(DB)


def clustered_conversion_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
