"""Compare split discovery on the router and its data-bearing config member."""
from bson import BSON, Int64, MaxKey, MinKey

from router_chunks import layout
from split_vector_cases import MB


def run(conn, direct):
    checks = []

    def check(endpoint, body, database="shop"):
        reply = endpoint[database].command(body, check=False)
        result = {key: value for key, value in reply.items()
                  if key not in ("$clusterTime", "operationTime", "topologyVersion")}
        checks.append((next(iter(body)), BSON.encode(result)))
        return result

    def fill(name, count, size):
        def record(i):
            row = {"_id": i, "v": i // 3, "x": i, "z": {"a": i}, "array": [i, i + 1], "payload": ""}
            row["payload"] = "s" * (size - len(BSON.encode(row)))
            assert len(BSON.encode(row)) == size
            return row

        collection = conn.shop[name]
        collection.insert_many([record(i) for i in range(count)])
        for key in [[("v", 1), ("x", -1)], [("x", -1)], [("array", 1)], [("z.a", 1)]]:
            collection.create_index(key)
        return collection

    cases = [("exact", 8, 131072), ("even", 60, 65536), ("uneven", 19, 170000), ("large", 4, 1050000)]
    for label, count, size in cases:
        name = "split_points_" + label
        ns = "shop." + name
        rows = fill(name, count, size)
        if label == "even":
            conn.admin.command({"shardCollection": ns, "key": {"v": 1}})
            conn.admin.command({"split": ns, "middle": {"v": 10}})
            before = layout(conn, name)
        for endpoint in (conn, direct):
            for field in ("_id", "v", "x", "z.a", "array"):
                key = {field: -1 if field == "x" else 1}
                for command in ("splitVector", "autoSplitVector"):
                    automatic = command == "autoSplitVector"
                    base = {command: name if automatic else ns, "keyPattern": key, "maxChunkSizeBytes": MB,
                            "min": {}, "max": {}}
                    variants = [
                        {}, {"min": {field: 2}, "max": {field: 8}},
                        {"min": {field: 0}, "max": {field: 1}},
                        {"min": {field: MinKey()}, "max": {field: MaxKey()}},
                        {"min": {field: 10}, "max": {field: 10}}, {"maxChunkSizeBytes": 2*MB},
                    ]
                    if automatic:
                        variants.extend([{"limit": 1}, {"limit": 2}, {"limit": -1}, {"limit": Int64(1)}])
                    else:
                        variants.extend([{"force": True}, {"maxChunkObjects": 2}, {"maxSplitPoints": 1},
                                         {"maxSplitPoints": 0}, {"maxSplitPoints": -1}])
                    for variant in variants:
                        reply = check(endpoint, {**base, **variant})
                        if not variant and field == "_id" and label == "even":
                            expected = [14, 29, 44] if automatic else [8, 17, 26, 35, 44, 53]
                            assert reply["splitKeys"] == [{"_id": p} for p in expected], reply
                check(endpoint, {"checkShardingIndex": ns, "keyPattern": key})
            split = {"splitVector": ns, "keyPattern": {"v": 1}, "force": True}
            check(endpoint, split, "admin")
            check(endpoint, {"splitVector": ns})
            check(endpoint, {**split, "min": {"v": 1}})
            check(endpoint, {**split, "help": True})
            auto = {"autoSplitVector": name, "keyPattern": {"v": 1}, "maxChunkSizeBytes": MB,
                    "min": {}, "max": {}}
            for fields in [{"maxChunkSizeBytes": 0}, {"autoSplitVector": "absent"}, {"help": True},
                           {"apiVersion": "2"}, {"apiStrict": True}, {"apiVersion": "1", "apiStrict": True},
                           {"keyPattern": {"missing": 1}}, {"readConcern": {"level": "majority"}}]:
                check(endpoint, {**auto, **fields})
        if label == "even":
            assert layout(conn, name) == before
        assert rows.count_documents({}) == count
        rows.drop()
    return checks
