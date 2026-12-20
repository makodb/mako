"""Exchange physical BSON Columns between Mako and MongoDB 8.0."""
from datetime import timedelta

from bson import BSON, Binary, Decimal128, Int64, ObjectId, Timestamp

from timeseries_unpack_cases import BASE, START, UNPACK
from timeseries_catalog_cases import META, BUCKET

DB = "timeseries_interop"


def samples():
    # Exercise nonuniform date deltas, column skips, strings, repeated words,
    # signed and unsigned boundaries, nested interleaved shapes and late writes.
    yield "scalar", [[{
        "_id": i, "at": START + timedelta(milliseconds=i * (i + 10)), "site": "north",
        "long": Int64(2**56 - i), "decimal": Decimal128(f"{100 + i}.03"),
        "value": i * 0.25, "code": f"A{i:06d}", "flag": i % 2 == 0,
        "bytes": Binary(i.to_bytes(5, "little"), 128),
        "stamp": Timestamp(2**31 + i, i * 3), "oid": ObjectId(f"f0100000aabbccddee{i:06x}"),
        **({"sometimes": -i} if i % 3 == 2 else {}),
    } for i in range(96)]]
    yield "repeats", [[{
        "_id": i, "at": START + timedelta(milliseconds=100 * i), "site": 42,
        "uniform": 99, "nil": None, "txt": "meter " + str(i // 200),
        **({"rare": i} if i in (2, 660, 997) else {}),
    } for i in range(1000)]]
    yield "nested", [[{
        "_id": i, "at": START + timedelta(seconds=i), "site": ["test", {"a": "A", "b": 4}],
        "obj": {"i": i, "b": [i * 2, "fixed", {"inner": i // 2}]},
        "array": [i, {"name": str(i % 3), "y": i * 0.1}, [False, True]],
        **({"sparse": {"x": i, "y": 5}} if i % 5 != 0 else {}),
    } for i in range(70)]]
    yield "late", [[{"_id": 100 * j + i, "at": START + timedelta(seconds=s),
                     "site": "west", "n": s, "accumulated": Int64(s * 10)}
                    for i, s in enumerate(times)]
                   for j, times in enumerate(([2, 10, 5, 6], [-2, -3, 1], [11, 9, 15]))]


def verify(rows, expected, label):
    assert len(rows) == len(expected), (label, len(rows), len(expected))
    for i, (row, source) in enumerate(zip(rows, expected, strict=True)):
        assert BSON.encode(row) == BSON.encode(source), (label, i, row, source)
    return len(rows)


def timeseries_interop_cases(addresses, client):
    checks = 0
    with client(addresses[0]) as mako, client(addresses[1]) as mongo:
        servers = [mako[DB], mongo[DB]]
        for db in servers:
            db.client.drop_database(DB)
        try:
            for name, batches in samples():
                fields = list(dict.fromkeys(k for batch in batches for doc in batch for k in doc))
                projection = {"$replaceWith": {k: "$" + k for k in fields}}
                expected = [{k: doc[k] for k in fields if k in doc}
                            for batch in batches for doc in sorted(batch, key=lambda d: d["at"])]
                buckets = []
                for index, db in enumerate(servers):
                    db.create_collection(name, timeseries=META)
                    for batch in batches:
                        result = db.command({"insert": name, "documents": batch})
                        assert result.get("n") == len(batch), (name, result)
                    rows = list(db[name].aggregate([projection], batchSize=7))
                    checks += verify(rows, expected, (index, name, "logical"))
                    physical = list(db[BUCKET + name].find())
                    assert len(physical) == 1, (index, name, len(physical))
                    bucket = physical[0]
                    assert bucket["control"]["version"] == (3 if name == "late" else 2)
                    assert bucket["control"]["count"] == len(expected)
                    assert set(bucket["data"]) == set(fields) - {"site"}
                    assert all(v.subtype == 7 for v in bucket["data"].values())
                    buckets.append(physical)
                    checks += 1
                for index, db in enumerate(servers):
                    raw = db["incoming_" + name]
                    raw.insert_many(buckets[1 - index])
                    rows = list(raw.aggregate([{UNPACK: BASE}, projection], batchSize=3))
                    checks += verify(rows, expected, (index, name, "foreign bucket"))
        finally:
            for db in servers:
                db.client.drop_database(DB)
    return checks
