"""Verify dynamic build and collection UUIDs and the physical rollback."""
import re
from uuid import UUID

from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure

from timeseries_catalog_cases import BUCKET, META
from timeseries_indexes_cases import create, spec
from timeseries_measurements_cases import reading

DB = "timeseries_index_builds"
UUID_TEXT = r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}"


def failed_build(db, name, specs, code):
    bucket = BUCKET + name
    physical = db.command({"listCollections": 1, "filter": {"name": bucket}})["cursor"]["firstBatch"][0]
    collection_id = physical["info"]["uuid"].as_uuid()
    try:
        db.command(create(name, *specs))
    except OperationFailure as exc:
        reply = exc.details
    else:
        raise AssertionError((name, "build unexpectedly succeeded"))
    assert reply["code"] == code, (name, reply)
    message = reply["errmsg"]
    match = re.match(f"^Index build failed: ({UUID_TEXT}): Collection ({re.escape(db.name + '.' + bucket)}) "
                     rf"\( ({UUID_TEXT}) \) :: caused by :: ", message)
    assert match, (name, message)
    build = UUID(match[1])
    assert build != collection_id and collection_id == UUID(match[3])
    # A repeated build UUID on the empty-collection path must match.
    message = message.replace(str(build), "<build>").replace(str(collection_id), "<collection>")
    assert not re.search(UUID_TEXT, message), message
    if code in (5930501, 183493, 183934, 167551):
        match = re.search(r"totalRecords: (\d+); durationMillis: (\d+)ms; phase: collection scan; "
                          r"collectionScanPosition: (.+?); readSource:", message)
        assert match, message
        completed = int(match[1])
        entries = list(db[bucket].find().sort("_id", 1))
        assert completed == len(entries) - 1
        if completed:
            assert match[3] == f"RecordId(64{entries[completed - 1]['_id']})", message
            message = message.replace(match[3], "RecordId(<bucket>)")
        else:
            assert match[3] == "(None)"
        message = re.sub(r"durationMillis: \d+ms", "durationMillis: <elapsed>", message)
    reply["errmsg"] = message
    return reply


def attempts():
    first = spec({"n": 1}, "x")
    for docs in [[], [reading(0, site=2, n=3)]]:
        for other, code in [(spec({"n": -1}, "x"), 86), (spec({"n": 1}, "y"), 85),
                            (first, 68 if not docs else 96), (spec({"site": 1}, "x"), 86)]:
            yield [first, other], docs, code
    for before in [0, 1, 3, 4, 7, 12]:
        for path in ["n", "n.v"]:
            docs = [reading(j, seconds=3600 * j, site=j, n={"v": j}) for j in range(before)]
            docs.append(reading(before, seconds=3600 * before, site=before,
                                n=[1] if path == "n" else {"v": [1, 2]}))
            yield [spec({"i": 1}, "safe"), spec({path: 1}, "invalid")], docs, 5930501
    for before in [0, 1, 5]:
        for location, code in [(1, 183934), ([0, 91], 167551),
                               ({"type": "MultiPoint", "coordinates": [[1, 2], [3, 4]]}, 183493)]:
            docs = [reading(i, seconds=3600 * i, site=i, loc=[i, 2]) for i in range(before)]
            docs.append(reading(before, seconds=3600 * before, site=before, loc=location))
            yield [spec({"i": 1}, "safe"), spec({"loc": "2dsphere"}, "badpoint")], docs, code


def duplicated_fields(db):
    name = "filter"
    db.command({"create": name, "timeseries": META})
    docs = [reading(j, site={"x": j, "y": 1}, n=3) for j in range(4)]
    assert db.command({"insert": name, "documents": docs})["n"] == len(docs)
    f = {"site.y": 1, "site.x": 2, "n": 3}
    db.command(create(name, spec({"at": -1}, partialFilterExpression=f)))
    opts = CodecOptions(document_class=RawBSONDocument)
    for size in [101, 0, 1]:
        cursor = db.command({"listIndexes": BUCKET + name, "cursor": {"batchSize": size}},
                            codec_options=opts)["cursor"]
        rows = list(cursor["firstBatch"])
        while cursor["id"]:
            cursor = db.command({"getMore": cursor["id"], "collection": BUCKET + name, "batchSize": 2},
                                codec_options=opts)["cursor"]
            rows.extend(cursor["nextBatch"])
        assert len(rows) == 2
        raw = rows[1]["partialFilterExpression"].raw
        assert raw.count(b"$and\x00") == 2, raw.hex()
        yield {"pattern": raw, "descriptor": rows[1].raw}
    for extra in [{"n": 3}, {"n": {"$lt": 9}}, {}]:
        result = db.command({"find": name, "hint": "extra", "filter": extra, "projection": {"_id": 1}})
        assert result["cursor"]["firstBatch"] == [{"_id": 2}], result
        yield result


def capture_live(address, client):
    with client(address) as conn:
        conn.drop_database(DB)
        db = conn[DB]
        try:
            yield from duplicated_fields(db)
            for i, (specs, docs, code) in enumerate(attempts()):
                name = f"trial{i}"
                db.command({"create": name, "timeseries": META})
                if docs:
                    assert db.command({"insert": name, "documents": docs})["n"] == len(docs)
                yield failed_build(db, name, specs, code)
                for target in [name, BUCKET + name]:
                    result = db.command({"listIndexes": target, "includeBuildUUIDs": True})
                    assert [x["name"] for x in result["cursor"]["firstBatch"]] == ["site_1_at_1"]
                    yield result
                yield db.command(create(name, spec({"i": 1}, "safe")))
                assert db.command({"count": name, "hint": "safe"})["n"] == len(docs)
                yield db.command({"dropIndexes": name, "index": "safe"})
        finally:
            conn.drop_database(DB)


def timeseries_index_builds_cases(addresses, client):
    observed, reference = [list(capture_live(a, client)) for a in addresses]
    for left, right in zip(observed, reference, strict=True):
        assert BSON.encode(left) == BSON.encode(right), (left, right)
    return len(reference)
