"""Logical and physical time-series metadata from cluster and index stages."""
from aggregation_replay import aggregate, capture_commands, capture_pipeline, compare_pipeline
from storage_catalog_cases import STABLE, TYPES
from timeseries_catalog_cases import BUCKET, STRICT, TIME, catalog_specs

DB = "timeseries_diagnostics"


def inspect(name, label):
    for target in [name, BUCKET + name]:
        for i, pipeline in enumerate([
            [{"$indexStats": {}}, {"$project": {"host": 0, "accesses.since": 0}}],
            [{"$indexStats": {}}, {"$project": {"host": {"$type": "$host"},
                                              "since": {"$type": "$accesses.since"},
                                              "ops": {"$type": "$accesses.ops"}}}],
            [{"$listCatalog": {}}, *STABLE],
            [{"$listCatalog": {}}, TYPES],
            [{"$planCacheStats": {}}],
        ]):
            for j, api in enumerate([{}, STRICT]):
                yield f"{label}-{target}-{i}-{j}", aggregate(pipeline, 0 if i % 2 else 1, target, **api), []
    for i, spec in enumerate([{}, {"shards": True}, {"tracked": True, "balancingConfiguration": True}]):
        pipe = [{"$listClusterCatalog": spec}, {"$match": {"ns": {"$in": [
            f"{DB}.{name}", f"{DB}.{BUCKET}{name}"]}}}, {"$project": {"info.uuid": 0}}, {"$sort": {"ns": 1}}]
        yield f"{label}-cluster-{i}", aggregate(pipe, 1, 1), []


def capture(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        try:
            records = []
            for i, opts in enumerate(catalog_specs()):
                name = f"meter_{i}"
                records += capture_pipeline(address, client, DB, [{"create": name, **opts}], inspect(name, name))
                if i in [0, 1, 4, 7]:
                    records += capture_pipeline(address, client, DB, [{"collMod": name, "expireAfterSeconds": 20}],
                                                inspect(name, name + "-ttl"))
            records += capture_commands(address, client, DB, [
                ("source", [], {"create": "regular"}),
                ("target", [], {"create": "reading", "timeseries": TIME}),
            ])
            for i, (source, target) in enumerate([
                ("reading", "regular"), ("reading", "new"), ("regular", "reading"),
                (BUCKET + "reading", "new"), ("regular", BUCKET + "reading"), ("regular", BUCKET + "new"),
            ]):
                records += capture_commands(address, client, "admin", [
                    (f"rename-{i}", [], {"renameCollection": f"{DB}.{source}", "to": f"{DB}.{target}"}),
                ])
            return records
        finally:
            conn.drop_database(DB)


def timeseries_diagnostics_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
