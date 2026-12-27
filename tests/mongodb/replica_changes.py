"""Compare resumable MongoDB 8.0 events, including the stable bytes of the tokens."""
from datetime import datetime

from bson import BSON, Binary, Decimal128, Int64, ObjectId, Timestamp
from pymongo.errors import OperationFailure


def read(stream):
    for _ in range(10):
        event = stream.try_next()
        if event is not None:
            return event
        if not stream.alive:
            break
    raise AssertionError(("missing change", stream.resume_token, stream.alive))


def canonical(event):
    # The cluster time and UUID are local to each server. Compare all other
    # token bytes, including type bits, transaction position and event identity.
    row = dict(event)
    token = dict(row.pop("_id"))
    raw = bytes.fromhex(token.pop("_data"))
    at = row.pop("clusterTime")
    assert isinstance(at, Timestamp)
    assert raw[:9] == b"\x82" + at.time.to_bytes(4, "big") + at.inc.to_bytes(4, "big")
    assert raw[9:14] == bytes.fromhex("2B042C0100") and raw[-1] == 4
    assert isinstance(row.pop("wallTime"), datetime)
    key = raw[14:]
    skip = 2 if key[0] == 41 else key[0] - 42 + 2
    assert key[skip - 1] == (111 if row["operationType"] == "invalidate" else 110)
    if key[skip] == 90:
        assert key[skip:skip + 3] == bytes((90, 16, 4))
        uuid = Binary(key[skip + 3:skip + 19], 4)
        if "collectionUUID" in row:
            assert row.pop("collectionUUID") == uuid
        before = row.get("stateBeforeChange", {}).get("collectionOptions")
        if before:
            assert before.pop("uuid") == uuid
        key = key[:skip] + key[skip + 19:]
    if "txnNumber" in row:
        assert isinstance(row.pop("txnNumber"), Int64)
        assert row.pop("lsid")["id"].subtype == 4
    return list(row), row, key, token


def check(conn):
    db = conn.changes
    coll = db.rows
    result = []
    with coll.watch(batch_size=2, max_await_time_ms=60) as stream:
        initial = stream.resume_token
        assert bytes.fromhex(initial["_data"])[9:] == bytes.fromhex("2B0429296E1404")
        assert stream.try_next() is None and stream.alive
        coll.insert_one({"_id": 1, "v": 0, "obj": {"n": 1}, "a": [1, 2]})
        coll.update_one({}, {"$inc": {"obj.n": 1}, "$unset": {"v": 1}, "$set": {"a.1": 4}})
        coll.replace_one({}, {"k": 1})
        coll.delete_one({})
        coll.insert_one({"_id": "abc", "v": 1})
        changes = [read(stream) for _ in range(5)]
        result.extend(map(canonical, changes))
        assert stream.try_next() is None
        assert len({e["_id"]["_data"] for e in changes}) == 5
        with coll.watch(resume_after=initial, batch_size=2, max_await_time_ms=60) as again:
            for expected in changes:
                assert read(again) == expected
                result.append(again.resume_token == expected["_id"])
        for index, event in enumerate(changes[:-1]):
            for option in ("resume_after", "start_after", "start_at_operation_time"):
                start = option.startswith("start_at")
                opts = {option: event["clusterTime"] if start else event["_id"]}
                with coll.watch(**opts, max_await_time_ms=60) as again:
                    actual = read(again)
                    assert actual == changes[index + (0 if start else 1)]
                    result.append(canonical(actual))
        db.unrelated.insert_one({"_id": 1})
        assert stream.try_next() is None and stream.alive
        high = stream.resume_token
        assert high != changes[-1]["_id"]
        coll.drop()
        dropped, invalidated = read(stream), read(stream)
        result.extend([canonical(dropped), canonical(invalidated)])
        assert stream.try_next() is None and not stream.alive
    with coll.watch(resume_after=dropped["_id"], max_await_time_ms=60) as resumed:
        assert read(resumed) == invalidated
        result.append(resumed.try_next())
        assert not resumed.alive
    try:
        coll.watch(resume_after=invalidated["_id"]).close()
    except OperationFailure as exc:
        assert exc.code == 260
        result.append(exc.details["codeName"])
    else:
        raise AssertionError("resumeAfter accepted an invalidation")
    coll.insert_one({"_id": 21})
    with coll.watch(start_after=invalidated["_id"], max_await_time_ms=60) as resumed:
        result.append(canonical(read(resumed)))
    return result


def identifiers(conn):
    coll = conn.changes.identifiers
    ids = [0, -1, -4, 42, 128, 2147483647, Int64(3), Int64(123456789123),
           Int64(-(2**63)), Int64(2**63 - 1), 1.0, 0.25, 3.14, -12.25,
           Decimal128("1.23"), ObjectId("63112233445566778899aabb"), None, False,
           True, datetime(1970, 1, 1), Timestamp(21, 1), Binary(b"xyz"),
           "a\x00b", {"a": 1, "b": "foo", "c": [1, 2]}, {"i": Int64(4), "f": 3.5},
           -0.25, 0.125, 0.75, 1.5, 1.25, 126.9, 128.25, 10000000000.1, 1.1e40,
           1e-13, 1e-46, 1e-220, Decimal128("9"), Decimal128("10.0"),
           Decimal128("20.25"), Decimal128("-90")]
    with coll.watch(batch_size=3, max_await_time_ms=80) as stream:
        for key in ids:
            coll.insert_one({"_id": key})
        rows = [read(stream) for _ in ids]
        for event, key in zip(rows, ids):
            assert BSON.encode(event["documentKey"]) == BSON.encode({"_id": key}), (key, event)
        result = list(map(canonical, rows))
    for i in (3, 6, 8, 11, 14, 20, 23, 24):
        with coll.watch(resume_after=rows[i]["_id"], max_await_time_ms=60) as resumed:
            assert read(resumed) == rows[i + 1]
            result.append(True)
    return result


def ddl(conn):
    db = conn.changes_ddl
    result = []
    common = {"max_await_time_ms": 50, "batch_size": 2}
    with db.watch(**common, show_expanded_events=True) as expanded, \
            db.watch(**common) as ordinary, db.d.watch(**common, show_expanded_events=True) as renamed:
        db.create_collection("c", validator={"n": {"$gt": -2}})
        db.c.create_index("n")
        db.c.insert_one({"_id": 1, "n": 2, "x": [1, 2], "a": {"b": 1}})
        db.c.create_index("z")
        db.command("collMod", "c", validationLevel="off")
        db.command("collMod", "c", index={"name": "z_1", "hidden": True})
        db.c.update_one({}, {"$inc": {"x.0": 1, "a.b": 1}})
        db.c.update_one({}, {"$set": {"a.0.z": 10}})
        db.c.delete_one({})
        db.c.drop_indexes()
        db.c.rename("d")
        db.d.insert_one({"_id": 2})
        db.d.drop()
        db.create_collection("w")
        conn.drop_database(db.name)
        for stream, size in [(expanded, 18), (ordinary, 10), (renamed, 2)]:
            events = [read(stream) for _ in range(size)]
            assert events[-1]["operationType"] == "invalidate", events
            result.extend(map(canonical, events))
            assert stream.try_next() is None and not stream.alive
    return result


def transactions(conn):
    db = conn.changes_txn
    db.create_collection("a")
    db.create_collection("b")
    result = []
    with db.watch(max_await_time_ms=60, batch_size=1) as feed, conn.start_session() as session:
        session.start_transaction()
        db.a.insert_one({"_id": 0}, session=session)
        session.abort_transaction()
        assert feed.try_next() is None
        session.start_transaction()
        db.a.insert_one({"_id": 1, "n": 1}, session=session)
        db.b.insert_one({"_id": 2, "n": 0}, session=session)
        db.a.update_one({}, {"$inc": {"n": 2}}, session=session)
        db.b.delete_one({}, session=session)
        assert feed.try_next() is None
        session.commit_transaction()
        events = [read(feed) for _ in range(4)]
        assert len({e["clusterTime"] for e in events}) == 1
        assert len({e["_id"]["_data"] for e in events}) == 4
        assert all(e["lsid"]["id"] == session.session_id["id"] for e in events)
        assert len({e["txnNumber"] for e in events}) == 1
        result.extend(map(canonical, events))
        for i in range(3):
            with db.watch(resume_after=events[i]["_id"], max_await_time_ms=60) as again:
                for expected in events[i + 1:]:
                    assert read(again) == expected
                    result.append(canonical(expected))
                assert again.try_next() is None
        with db.a.watch(resume_after=events[0]["_id"], max_await_time_ms=60) as only:
            assert read(only) == events[2]
            assert only.try_next() is None
            result.append(True)
    return result


def pipeline(conn):
    db = conn.changes
    coll = db.pipeline
    output = []
    steps = [
        {"$match": {"operationType": {"$in": ["update", "insert"]}, "ns.coll": coll.name}},
        {"$addFields": {"score": {"$multiply": ["$fullDocument.n", 2]}}},
        {"$project": {"score": 1, "kind": "$operationType", "number": "$documentKey._id"}},
    ]
    with coll.watch(steps, full_document="updateLookup", max_await_time_ms=50) as feed, \
            conn.watch([{"$match": {"ns.db": db.name, "ns.coll": coll.name}}],
                       full_document="updateLookup", max_await_time_ms=50) as cluster:
        for i in range(3):
            coll.insert_one({"_id": i, "n": i + 1})
        coll.update_one({"_id": 1}, {"$inc": {"n": 1}})
        coll.update_one({"_id": 1}, {"$inc": {"n": 10}})
        coll.delete_one({"_id": 0})
        for i in range(5):
            projected, original = read(feed), read(cluster)
            assert projected.pop("_id") == original["_id"]
            output.append(projected)
            output.append(canonical(original))
        output.append(canonical(read(cluster)))
        assert feed.try_next() is None and feed.alive
        coll.drop()
        assert feed.try_next() is None and not feed.alive
        output.append(canonical(read(cluster)))
        assert cluster.alive
    return output


def recovery(conn, saved=None):
    coll = conn.changes.recovery
    if saved is None:
        with coll.watch(max_await_time_ms=60) as stream:
            coll.insert_one({"_id": 10, "n": 1})
            event = read(stream)
            saved = stream.resume_token
            assert saved == event["_id"]
            coll.update_one({}, {"$inc": {"n": 2}})
            coll.insert_one({"_id": 11})
        return [canonical(event)], saved
    with coll.watch(resume_after=saved, batch_size=1, max_await_time_ms=60) as stream:
        coll.delete_one({"_id": 10})
        rows = [read(stream) for _ in range(3)]
        assert [e["operationType"] for e in rows] == ["update", "insert", "delete"]
        assert stream.try_next() is None
        return list(map(canonical, rows))


def validation(conn):
    db = conn.changes_errors
    db.create_collection("c")
    db.create_collection("view", viewOn="c", pipeline=[])
    coll = db.c
    output = []
    with coll.watch(max_await_time_ms=50) as feed:
        high = feed.resume_token
        coll.insert_one({"_id": 1, "n": 0})
        coll.update_one({}, {"$inc": {"n": 1}})
        event = read(feed)
        update = read(feed)
    start = {"startAtOperationTime": update["clusterTime"]}

    def failure(spec, code, d=db, name="c", pipeline=(), **opts):
        try:
            d.command({"aggregate": name, "pipeline": [{"$changeStream": spec}, *pipeline],
                       "cursor": {}, **opts})
        except OperationFailure as exc:
            assert exc.code == code, (spec, code, exc)
            output.append((exc.code, exc.details["codeName"]))
        else:
            raise AssertionError((spec, code))

    for database in (db, conn.local, conn.config, conn.admin):
        failure({"allChangesForCluster": True}, 72, database)
        if database.name != db.name:
            failure({}, 73, database)
    for name in ("system.views", "system.x"):
        failure({"showSystemEvents": True}, 73, name=name)
    failure({}, 166, name="view")
    failure({"resumeAfter": high, "startAfter": high}, 50865)
    for option in ("resumeAfter", "startAfter"):
        failure({option: high, **start}, 40674)
        for bad, code in [({}, 40647), ({"_data": 1}, 40647), ({"_data": "xyz"}, 9),
                          ({"_data": "abc"}, 9), ({"_data": "FF"}, 50811),
                          ({"_data": "AABB"}, 50816), ({"_data": ""}, 40649)]:
            failure({option: bad}, code)
    for level in ("local", "available", "snapshot", "linearizable"):
        failure({}, 72, readConcern={"level": level})
    for option in ("showExpandedEvents", "showSystemEvents", "showRawUpdateDescription"):
        failure({option: True}, 323, apiVersion="1", apiStrict=True)
    for spec in [{"$sort": {"clusterTime": 1}}, {"$unwind": "$fullDocument"},
                 {"$skip": 1}, {"$count": "n"}, {"$limit": 2},
                 {"$lookup": {"from": "c", "as": "out", "localField": "x", "foreignField": "_id"}},
                 {"$group": {"_id": None}}, {"$out": "unused"}, {"$unionWith": "c"}]:
        failure({}, 20, pipeline=[spec])
    for spec in [{"$project": {"_id": 0}}, {"$unset": "_id"}, {"$set": {"_id": 1}},
                 {"$replaceWith": "$ns"}]:
        failure(start, 280, pipeline=[spec])
    failure(start, 40602, pipeline=[{"$changeStream": {}}])
    for field in ("fullDocument", "fullDocumentBeforeChange"):
        failure({field: "required", **start}, 47)
    with coll.watch(full_document_before_change="whenAvailable", full_document="whenAvailable",
                    resume_after=event["_id"], max_await_time_ms=50) as again:
        output.append(canonical(read(again)))
    return output


IMAGES = "changeStreamPreAndPostImages"


def image_options(conn):
    db = conn.changes_options
    result = []

    def attempt(database, command):
        try:
            reply = database.command(command)
        except OperationFailure as exc:
            result.append((exc.code, exc.details["codeName"], exc.details["errmsg"]))
        else:
            result.append(reply["ok"])

    for i, value in enumerate([{"enabled": True}, {"enabled": False}, {}, True,
                               {"enabled": True, "x": 1}, {"enabled": 2}, None]):
        name = f"options{i}"
        attempt(db, {"create": name, IMAGES: value})
        result.append(next(db.list_collections(filter={"name": name}), {}).get("options"))
    db.create_collection("c")
    for value in [{"enabled": True}, {"enabled": False}, {}, True,
                  {"enabled": True, "x": 1}, {"enabled": 2}, None, {"enabled": True}]:
        attempt(db, {"collMod": "c", IMAGES: value})
        result.append(next(db.list_collections(filter={"name": "c"}))["options"])
    for d in [conn.admin, conn.config, conn.local]:
        attempt(d, {"create": "image_options", IMAGES: {"enabled": True}})
    attempt(db, {"create": "cap", "capped": True, "size": 8192, IMAGES: {"enabled": True}})
    attempt(db, {"create": "view", "viewOn": "c", "pipeline": [], IMAGES: {"enabled": True}})
    attempt(db, {"create": "ts", "timeseries": {"timeField": "t"}, IMAGES: {"enabled": True}})
    for n in [30, 600, "off"]:
        attempt(conn.admin, {"setClusterParameter": {
            "changeStreamOptions": {"preAndPostImages": {"expireAfterSeconds": n}}}})
        entry, = conn.admin.command("getClusterParameter", "changeStreamOptions")["clusterParameters"]
        assert entry == conn.config.clusterParameters.find_one({"_id": "changeStreamOptions"})
        assert isinstance(entry.pop("clusterParameterTime"), Timestamp)
        result.append(entry)
    return result


def images(conn):
    db = conn.changes_images
    coll = db.create_collection("rows", changeStreamPreAndPostImages={"enabled": True})
    opts = dict(max_await_time_ms=60, full_document="required",
                full_document_before_change="required", show_expanded_events=True)
    with coll.watch(batch_size=2, **opts) as stream:
        coll.insert_one({"_id": 1, "n": 2, "a": [{"i": 1}]})
        coll.update_one({}, {"$inc": {"n": 1, "a.0.i": 1}})
        coll.replace_one({}, {"n": 4})
        with conn.start_session() as session:
            session.start_transaction()
            coll.delete_one({}, session=session)
            session.abort_transaction()
            with session.start_transaction():
                coll.update_one({"_id": 1}, {"$inc": {"n": 1}}, session=session)
                coll.insert_one({"_id": 2, "v": 2}, session=session)
                coll.update_one({"_id": 1}, {"$inc": {"n": 1}}, session=session)
                coll.update_one({"_id": 2}, {"$inc": {"v": 3}}, session=session)
                coll.delete_one({"_id": 1}, session=session)
        coll.find_one_and_update({"_id": 2}, {"$inc": {"v": 1}})
        coll.find_one_and_delete({"_id": 2})
        db.command({"collMod": "rows", IMAGES: {"enabled": False}})
        events = [read(stream) for _ in range(11)]
        assert events[3]["fullDocument"]["n"] == 5 and events[5]["fullDocument"]["n"] == 6
        assert events[3]["fullDocumentBeforeChange"]["n"] == 4
        assert events[-1]["operationType"] == "modify"
        assert events[3]["lsid"]["id"] == events[5]["lsid"]["id"]
        assert stream.try_next() is None
        with coll.watch(resume_after=events[3]["_id"], **opts) as again:
            assert [read(again) for _ in events[4:]] == events[4:]
        uuid = events[0]["collectionUUID"]
        rows = list(conn.config["system.preimages"].find({"_id.nsUUID": uuid}))
        assert len(rows) == 8, rows
        images_by_time = {}
        for row in rows:
            key = row["_id"]
            assert isinstance(key["applyOpsIndex"], Int64)
            assert isinstance(row["operationTime"], datetime)
            images_by_time[(key["ts"], key["applyOpsIndex"])] = row
        results = []
        for i, ordinal in [(1, 0), (2, 0), (3, 0), (5, 2), (6, 3), (7, 4), (8, 0), (9, 0)]:
            row = images_by_time[events[i]["clusterTime"], ordinal]
            assert row["preImage"] == events[i]["fullDocumentBeforeChange"]
            results.append((ordinal, row["preImage"]))
        results.extend(map(canonical, events))
        return results


def split_events(conn):
    db = conn.changes_split
    coll = db.rows
    split = {"$changeStreamSplitLargeEvent": {}}
    grow = {"$addFields": {"b": "$fullDocument.buf", "a": "$fullDocument.buf",
                           "extra": {"$literal": 123}}}
    opts = {"max_await_time_ms": 80, "batch_size": 1}
    result = []

    def failure(pipeline, code, **options):
        try:
            db.command({"aggregate": coll.name, "pipeline": [{"$changeStream": options}, *pipeline],
                        "cursor": {"batchSize": 1}})
        except OperationFailure as exc:
            assert exc.code == code, (code, exc)
            result.append((exc.code, exc.details["codeName"], exc.details.get("errorLabels")))
        else:
            raise AssertionError(("missing error", code))

    failure([split, split], 7182802)
    failure([split, {"$match": {}}], 7182802)
    failure([{"$changeStreamSplitLargeEvent": {"extra": 1}}], 7182800)
    size = 9 * 1024 * 1024
    with coll.watch([grow, split], **opts) as stream:
        coll.insert_one({"_id": 1, "buf": "z" * size})
        coll.insert_one({"_id": 2, "buf": "x"})
        fragments = [read(stream) for _ in range(3)]
        last = read(stream)
    assert "splitEvent" not in last and last["documentKey"] == {"_id": 2}
    failure([grow], 10334, startAtOperationTime=fragments[0]["clusterTime"])
    for i, row in enumerate(fragments):
        assert row["splitEvent"] == {"fragment": i + 1, "of": 3}
        key = row["_id"]["_data"]
        result.append((list(row), row["splitEvent"], key[-18:]))
        large = row.get(["a", "b", "fullDocument"][i])
        if i == 2:
            large = large["buf"]
        assert len(large) == size and large.count("z") == size
        failure([grow], 280, resumeAfter=row["_id"])
        with coll.watch([grow, split], resume_after=row["_id"], **opts) as resumed:
            expected = fragments[i + 1] if i < 2 else last
            assert read(resumed) == expected
            result.append(True)

    # Only _id, a and b survive the projection. The second event is
    # exactly one byte over the server's limit including the resume token.
    edge = db.boundary
    edge.insert_one({"_id": 1, "buf": "X" * (1024 * 1024)})
    at = edge.find_one({"_id": 1}, {"_id": 1})
    assert at == {"_id": 1}
    timestamp = conn.local["oplog.rs"].find_one({"ns": edge.full_name, "op": "i"})["ts"]
    for extra in (7800, 7801):
        pair = {"a": {"$concat": ["$fullDocument.buf"] * 8},
                "b": {"$concat": ["$fullDocument.buf"] * 8 + ["x" * extra]}}
        with edge.watch([{"$project": pair}, split], start_at_operation_time=timestamp, **opts) as stream:
            first = read(stream)
            assert ("splitEvent" in first) == (extra == 7801)
            result.append((extra, len(BSON.encode(first)), first.get("splitEvent")))
    try:
        db.command({"aggregate": edge.name, "pipeline": [
            {"$changeStream": {"startAtOperationTime": timestamp}}, {"$project": {"obj": pair}}, split
        ], "cursor": {"batchSize": 1}})
    except OperationFailure as exc:
        assert exc.code == 7182500, exc
        result.append((exc.code, exc.details["errmsg"]))
    else:
        raise AssertionError("nested fields must never be divided across fragments")
    return result
