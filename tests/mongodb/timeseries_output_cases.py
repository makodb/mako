"""Terminal time-series output, deferred execution and atomic replacement."""
from uuid import UUID

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline, normalize_collection_uuids
from timeseries_catalog_cases import BUCKET, TIME, META, SPAN, ROUND, STRICT, WEAK, definitions, specifications
from timeseries_measurements_cases import LOGICAL, PHYSICAL, reading

DB = "timeseries_output"
OTHER = DB + "_other"
SOURCE = "source"
SINK = "target"
DOCS = [reading(i, t, site=i % 2, n=2 * i) for i, t in enumerate([1, 3, 5, 7, 9, 21, 27, 36])]
WINDOWS = [TIME, META, {**META, "granularity": "minutes"}, {**TIME, "granularity": "hours"},
           {**META, SPAN: 120, ROUND: 120}]


def target(spec=None, name=SINK, db=DB):
    return {"db": db, "coll": name, **({"timeseries": spec} if spec is not None else {})}


def output(arg, batch=101, source=SOURCE, before=(), **options):
    return aggregate([*before, {"$out": arg}], batch, source, **options)


def verify(label, name=SINK, db=DB, *, catalog=False):
    if catalog:
        yield from definitions(db, name, label)
    yield label + "-reading", aggregate([{"$sort": {"_id": 1}}, LOGICAL], 2, name), []
    yield label + "-buckets", aggregate([{"$sort": {"meta": 1, "control.min.at": 1}},
                                          PHYSICAL], 1, BUCKET + name), []


def parse_cases():
    for i, spec in enumerate(specifications()):
        arg = {**target(name=f"syntax{i}"), "timeseries": spec}
        yield f"syntax{i}", output(arg, i % 2, source="empty"), []


def replacements(spec, i):
    for j, arg in enumerate([SINK, target(), target(spec), target(TIME), target(META),
                             target({**META, "granularity": "seconds"}), target({**META, SPAN: 3600}),
                             target({**META, SPAN: 3600, ROUND: 3600}), target({**META, ROUND: 90}),
                             target({**META, "metaField": "zone"}), target({"timeField": "date"})]):
        label = f"replace{i}-{j}"
        for batch in [101, 0]:
            before = [{"$match": {"i": {"$gte": j % 3}}}, {"$sort": {"_id": 1}}]
            yield f"{label}-{batch}", output(arg, batch, before=before), []
        if i == 1 and j == 6:
            # MongoDB 8.0.38 replaces this target before returning error 72.
            # Check the response above. Restore a known target here, then
            # check rollback and the original UUID in the Mako-only test.
            yield label + "-reset", output(SINK, before=[{"$sort": {"_id": 1}}]), []
        yield from verify(label, catalog=j in (0, 2))
    yield f"self{i}", output(SINK, 0, SINK, [{"$sort": {"_id": 1}}, {"$limit": 3}]), []
    yield from verify(f"self{i}")
    yield f"merge{i}", aggregate([{"$merge": SINK}], 1, SOURCE), []
    yield f"merge-empty{i}", aggregate([{"$merge": SINK}], 1, "empty"), []
    yield f"merge-spec{i}", aggregate([{"$merge": {"into": target(spec)}}], 1, SOURCE), []
    yield from verify(f"merged{i}")
    yield f"clear{i}", output(SINK, source="empty"), []
    yield from verify(f"clear{i}", catalog=True)


def capture(address, client):
    records = []

    def run(cases, setup=(), db=DB):
        records.extend(capture_pipeline(address, client, db, list(setup), cases))

    with client(address) as conn:
        for db in [DB, OTHER]:
            conn.drop_database(db)
        try:
            run(parse_cases(), [{"insert": SOURCE, "documents": DOCS}, {"create": "empty"}])
            for i, spec in enumerate(WINDOWS):
                run([(f"fresh{i}", output(target(spec), 0, **STRICT), []),
                     *verify(f"fresh{i}", catalog=True)], [{"drop": SINK}])
                run(replacements(spec, i), [
                    {"drop": SINK}, {"create": SINK, "timeseries": spec, "expireAfterSeconds": 200000000},
                    {"createIndexes": SINK, "indexes": [{"name": "n", "key": {"n": 1}}]},
                    {"insert": SINK, "documents": [reading(99, 0, site=0)]}])
            for i, create in enumerate([{}, {"capped": True, "size": 65536},
                                        {"viewOn": SOURCE, "pipeline": []}]):
                run([(f"conflict{i}-{b}", output(target(META), b), []) for b in [0, 1]],
                    [{"drop": SINK}, {"create": SINK, **create}])
                run([(f"unchanged{i}", aggregate([LOGICAL], 1, SINK), [])])
            # A fresh target may be created by another writer before getMore.
            start = [{"drop": SINK}]
            for i, reset in enumerate([
                [{"create": SINK}],
                [{"create": SINK, "timeseries": TIME}],
                [{"create": SINK, "timeseries": META}],
                [{"create": SINK, "timeseries": META},
                 {"createIndexes": SINK, "indexes": [{"key": {"i": 1}, "name": "extra"}]}],
            ]):
                run([(f"race{i}", output(target(META), 0), reset), *verify(f"race{i}", catalog=True)], start)

            run([("orphan", output(target(META)), []), *verify("orphan", catalog=True)],
                [*start, {"create": BUCKET + SINK, "timeseries": META}])
            for i, opts in enumerate([{}, {"collation": {"locale": "simple"}}, {"collation": WEAK}]):
                run([(f"locale{i}", output(target(META), **opts), []),
                     *verify(f"locale{i}", catalog=True)],
                    [*start, {"create": SINK, "timeseries": META, "collation": WEAK}])
            for i, spec in enumerate(WINDOWS):
                run([(f"cross{i}", output(target(spec, name="export" + str(i), db=OTHER), i % 2), [])])
                run(verify(f"cross{i}", "export" + str(i), OTHER, catalog=True), db=OTHER)
            run([("literal", output(target(TIME), 1, 1, [{"$documents": DOCS}]), []),
                 *verify("literal", catalog=True)], start)
            run([("write", output(target(META)), []), *verify("write")], start)
            for i, at in enumerate([None, 42, "$$REMOVE", "invalid", {"$literal": []}]):
                for b in (0, 1):
                    prefix = [{"$set": {"at": {"$cond": [{"$eq": ["$i", 5]}, at, "$at"]}}}]
                    run([(f"invalid-{i}-{b}", output(SINK, b, before=prefix), []),
                         *verify(f"invalid-{i}-{b}")])
            for record in records:
                error = record["expected"].get("errmsg", "")
                separator = ".system.buckets.tmp.agg_out."
                if separator in error:
                    before, tail = error.split(separator, 1)
                    uuid, after = tail.split(" :: caused by :: ", 1)
                    assert UUID(uuid).version == 4 and str(UUID(uuid)) == uuid
                    record["expected"]["errmsg"] = before + separator + "<uuid> :: caused by :: " + after
                    record["normalizeOutputUUID"] = True
            return normalize_collection_uuids(records)
        finally:
            for db in [DB, OTHER]:
                conn.drop_database(db)


def timeseries_output_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)
