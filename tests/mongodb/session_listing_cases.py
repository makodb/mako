"""Replay standalone local and stored session listings on a fixed set of IDs."""
from hashlib import sha256

from bson import Binary

from aggregation_replay import aggregate, capture_pipeline, compare_pipeline

LOCAL = "$listLocalSessions"
STORED = "$listSessions"
ALICE = {"user": "alice", "db": "app"}
BOB = {"user": "bob", "db": "app"}
ANON = {"user": "", "db": ""}
IDS = [Binary(sha256(f"session-list-test-{n}".encode()).digest()[:16], 4) for n in range(6)]
SESSIONS = [{"id": key} for key in IDS[:3]] + [
    {"id": key, "uid": Binary(sha256(name).digest())}
    for key, name in zip(IDS[3:], (b"alice@app", b"alice@other", b"bob@app"), strict=True)]
MATCH = {"$match": {"_id.id": {"$in": IDS}}}
ROWS = [MATCH, {"$project": {"lastUse": 0}}, {"$sort": {"_id.id": 1}}]


def cases():
    for stage, source in ((LOCAL, 1), (STORED, "system.sessions")):
        for i, value in enumerate([
            None, 0, [], 2.0, "str", True, {"unknown": None}, {"x": 1},
            *[{"allUsers": v} for v in (0, 1, 1.0, "true", [], {})],
            *[{"users": v} for v in (0, True, "str", {}, [1], [{}], [None, 2],
                                    [{"db": "abc"}], [{"user": "abc"}], [{**ALICE, "extra": 1}],
                                    [{**ALICE, "db": 0}], [{**ALICE, "user": None}],
                                    [ALICE, {**BOB, "user": []}])],
            {"allUsers": True, "users": [ALICE]}, {"users": [ALICE], "allUsers": True},
        ]):
            yield f"{stage}-parse-{i}", aggregate([{stage: value}, *ROWS], source=source), []
        for i, options in enumerate([
            {}, {"allUsers": True}, {"allUsers": False}, {"allUsers": None},
            {"users": None}, {"users": []}, {"users": [None]}, {"users": [ANON]},
            {"users": [ALICE]}, {"users": [BOB, ALICE]}, {"users": [ALICE, ANON]},
            {"users": [ALICE, ALICE]}, {"users": [{**ALICE, "db": "other"}]},
            {"users": [BOB], "allUsers": False}, {"users": [], "allUsers": True},
            {"users": [None], "allUsers": True},
        ]):
            for batch in (0, 1, 101):
                yield f"{stage}-filter-{i}-{batch}", aggregate([{stage: options}, *ROWS], batch, source), []
        first = {stage: {"allUsers": True}}
        for i, rest in enumerate([
            [{"$count": "total"}],
            [{"$group": {"_id": "$_id.uid", "n": {"$sum": 1}}}, {"$sort": {"_id": 1}}],
            [{"$project": {"used": {"$type": "$lastUse"}, "user": {"$type": "$user"}}},
             {"$sort": {"_id.id": -1}}, {"$skip": 1}, {"$limit": 3}],
        ]):
            yield f"{stage}-tail-{i}", aggregate([first, MATCH, *rest], 1, source), []
        for other in ("test", "system.sessions" if source == 1 else 1):
            for spec in ({}, 0, {"unknown": "bad"}):
                yield f"{stage}-namespace-{other}-{spec}", aggregate([{stage: spec}, *ROWS], source=other), []
        for strict in (True, False):
            for i, value in enumerate(({}, 1, {"unknown": 1})):
                yield f"{stage}-api-{strict}-{i}", aggregate(
                    [{stage: value}, *ROWS], 1, source, apiVersion="1", apiStrict=strict), []
        for i, prefix in enumerate(([first], [{"$limit": 1}], [{"$match": {}}])):
            yield f"{stage}-placement-{i}", aggregate([*prefix, first, *ROWS], source=source), []


def capture(address, client):
    return capture_pipeline(address, client, "config", [{"refreshSessions": SESSIONS}], cases())


def session_listing_cases(addresses, client):
    return compare_pipeline(addresses, client, capture)


def session_listing_lifecycle(addresses, client):
    """Run only with the background refresh disabled on the disposable servers."""
    from datetime import datetime
    from time import sleep
    from bson import BSON
    from aggregation_replay import run

    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.config
            late = Binary(sha256(b"listing-late").digest()[:16], 4)
            match = {"$match": {"_id.id": {"$in": [*IDS, late]}}}

            def read(batch):
                return db.command(aggregate([{LOCAL: {"allUsers": True}}, match], batch, 1))["cursor"]

            def next_batch(cursor):
                assert cursor["ns"] == "config.$cmd.aggregate"
                assert cursor["id"] and not cursor["firstBatch"]
                page = db.command({"getMore": cursor["id"], "collection": "$cmd.aggregate"})["cursor"]
                assert not page["id"]
                return page["nextBatch"]

            def last_use(rows):
                for row in rows:
                    assert list(row) == ["_id", "lastUse"] and isinstance(row["lastUse"], datetime)
                return {row["_id"]["id"]: row["lastUse"] for row in rows}

            def flush():
                connection.admin.command({"refreshLogicalSessionCacheNow": 1})

            db.command({"refreshSessions": SESSIONS})
            before = last_use(read(101)["firstBatch"])
            assert before.keys() == set(IDS)
            cursor = read(0)
            sleep(0.01)  # Distinguish two lastUse values at millisecond resolution.
            db.command({"refreshSessions": [SESSIONS[0], {"id": late}]})
            after = last_use(next_batch(cursor))
            assert after.keys() == before.keys() and after[IDS[0]] > before[IDS[0]]
            current = last_use(read(101)["firstBatch"])
            assert current.keys() == {*IDS, late} and current[IDS[0]] == after[IDS[0]]
            cursor = read(0)
            flush()
            assert not next_batch(cursor)
            assert not read(101)["firstBatch"]

            actual = []
            for phase in ("flushed", "ended", "removed", "reused"):
                if phase == "ended":
                    connection.admin.command({"endSessions": [SESSIONS[0]]})
                elif phase == "removed":
                    flush()
                elif phase == "reused":
                    db.command({"refreshSessions": [SESSIONS[0]]})
                    flush()
                for options in ({}, {"allUsers": True}, {"users": [ALICE]}, {"users": [ALICE, BOB]},
                                {"users": [ANON]}, {"users": [ANON, ALICE]}):
                    for batch in (0, 1, 101):
                        command = aggregate([{STORED: options}, *ROWS], batch, "system.sessions")
                        result = run(db, command, [])
                        assert result["ok"], (address, phase, options, result)
                        if options == {"allUsers": True}:
                            assert len(result["rows"]) == (5 if phase == "removed" else 6)
                        actual.append(BSON.encode(result))
            if expected is None:
                expected = actual
            else:
                for index, (left, right) in enumerate(zip(actual, expected, strict=True)):
                    assert left == right, (index, BSON(left).decode(), BSON(right).decode())
    return len(expected) + 5
