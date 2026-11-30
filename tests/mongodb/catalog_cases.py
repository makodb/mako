"""Collection lifecycle comparisons against the reference server."""
from bson import Binary, Decimal128, Int64
from pymongo.errors import OperationFailure


def error_code(database, command):
    try:
        database.command(command)
    except OperationFailure as error:
        return error.code
    raise AssertionError(f"command unexpectedly succeeded: {command}")


def exhausted(database, cursor, collection):
    rows = list(cursor.get("firstBatch", cursor.get("nextBatch", [])))
    while cursor["id"]:
        cursor = database.command({"getMore": Int64(cursor["id"]),
                                   "collection": collection, "batchSize": 1})["cursor"]
        rows.extend(cursor["nextBatch"])
    return rows


def killed(database, identifier, collection):
    request = {"getMore": Int64(identifier), "collection": collection}
    assert error_code(database, request) == 175
    assert error_code(database, request) == 43


def uuid_for(database, name):
    records = list(database.list_collections(filter={"name": name}))
    assert len(records) == 1
    record = records[0]
    assert record["name"] == name and record["type"] == "collection"
    assert record["options"] == {}
    assert record["info"]["readOnly"] is False
    assert record["idIndex"] == {"v": 2, "key": {"_id": 1}, "name": "_id_"}
    value = record["info"]["uuid"]
    assert isinstance(value, Binary) and value.subtype == 4 and len(value) == 16
    return value


def catalog_cases(addresses, client):
    summaries = []
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.catalog_compatibility
            assert list(database.list_collections()) == []
            assert database.command({"drop": "missing"}) == {"ok": 1.0}
            source = database.create_collection("source")
            identity = uuid_for(database, "source")
            assert database.command({"create": "source"})["ok"] == 1
            assert uuid_for(database, "source") == identity
            database.create_collection("target")
            assert sorted(database.list_collection_names()) == ["source", "target"]
            for query, expected in [
                ({"name": {"$in": ["source", "missing"]}}, ["source"]),
                ({"$or": [{"name": "source"}, {"name": "target"}]}, ["source", "target"]),
                ({"info.readOnly": False}, ["source", "target"]),
                ({"idIndex.key._id": {"$gte": 1}}, ["source", "target"]),
            ]:
                assert sorted(row["name"] for row in database.list_collections(filter=query)) == expected
            names = database.command({"listCollections": 1, "nameOnly": True,
                "authorizedCollections": True, "filter": {"type": "collection"}})["cursor"]
            assert sorted(exhausted(database, names, "$cmd.listCollections"), key=lambda row: row["name"]) == [
                {"name": "source", "type": "collection"}, {"name": "target", "type": "collection"}]
            assert list(database.list_collections(filter={"name": "missing"})) == []
            snapshot = database.command({"listCollections": 1, "cursor": {"batchSize": 0}})["cursor"]
            assert snapshot["id"] and not snapshot["firstBatch"]
            source.insert_many([{"_id": index} for index in range(6)])
            before = database.command({"find": "source", "batchSize": 1})["cursor"]
            point = database.command({"find": "source", "filter": {"_id": 3}, "batchSize": 0})["cursor"]
            assert point["id"] and not point["firstBatch"]
            assert exhausted(database, point, "source") == [{"_id": 3}]
            deferred = database.command({"find": "source", "filter": {"_id": 3}, "batchSize": 0})["cursor"]
            dropped = database.command({"drop": "source"})
            assert dropped == {"ok": 1.0, "nIndexesWas": 1, "ns": f"{database.name}.source"}
            source.insert_one({"_id": 99})
            assert uuid_for(database, "source") != identity
            killed(database, before["id"], "source")
            killed(database, deferred["id"], "source")
            snapshot_rows = exhausted(database, snapshot, "$cmd.listCollections")
            assert sorted(row["name"] for row in snapshot_rows) == ["source", "target"]
            assert next(row for row in snapshot_rows if row["name"] == "source")["info"]["uuid"] == identity
            assert list(source.find({})) == [{"_id": 99}]

            source.insert_one({"_id": 100})
            identity = uuid_for(database, "source")
            old_cursor = database.command({"find": "source", "batchSize": 1})["cursor"]
            round_trip_cursor = database.command({"find": "source", "batchSize": 1})["cursor"]
            source.rename("renamed")
            assert uuid_for(database, "renamed") == identity
            killed(database, old_cursor["id"], "source")
            database.renamed.rename("source")
            assert uuid_for(database, "source") == identity
            # The reference restores a cursor if the same collection returns
            # to its original namespace before the next getMore.
            assert sorted(row["_id"] for row in exhausted(database, round_trip_cursor, "source")) == [99, 100]
            database.target.insert_many([{"_id": 200}, {"_id": 201}])
            target_cursor = database.command({"find": "target", "batchSize": 1})["cursor"]
            rename = {"renameCollection": f"{database.name}.source", "to": f"{database.name}.target"}
            assert error_code(connection.admin, rename) == 48
            assert source.find_one({"_id": 99}) is not None
            assert database.target.find_one({"_id": 200}) is not None
            assert connection.admin.command({**rename, "dropTarget": True})["ok"] == 1
            assert uuid_for(database, "target") == identity
            killed(database, target_cursor["id"], "target")
            assert database.target.find_one({"_id": 200}) is None
            assert sorted(row["_id"] for row in database.target.find({})) == [99, 100]
            assert source.find_one({"_id": 99}) is None

            across = connection.catalog_destination
            before_cross = database.command({"find": "target", "batchSize": 1})["cursor"]
            assert connection.admin.command({"renameCollection": f"{database.name}.target",
                "to": f"{across.name}.moved"})["ok"] == 1
            assert uuid_for(across, "moved") != identity
            killed(database, before_cross["id"], "target")
            assert sorted(row["_id"] for row in across.moved.find({})) == [99, 100]
            assert error_code(connection.admin, {"renameCollection": f"{across.name}.moved",
                "to": f"{across.name}.moved"}) == 20
            assert error_code(database, {"renameCollection": f"{across.name}.moved",
                "to": f"{across.name}.other"}) == 13
            assert error_code(connection.admin, {"renameCollection": f"{across.name}.missing",
                "to": f"{across.name}.moved", "dropTarget": True}) == 26
            assert across.moved.find_one({"_id": 99}) is not None
            across.drop_collection("moved")
            across.drop_collection("moved")
            assert list(across.list_collections()) == []
            assert database.command({"find": "missing", "batchSize": 0})["cursor"]["id"] == 0
            database.create_collection("empty")
            empty = database.command({"find": "empty", "batchSize": 0})["cursor"]
            assert empty["id"] and exhausted(database, empty, "empty") == []
            summaries.append(sorted(database.list_collection_names()))
    assert summaries[0] == summaries[1]
    return len(summaries)


def database_drop_cases(addresses, client):
    summaries = []
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.database_drop
            for value in [1, Int64(1), 1.0, 1.9, Decimal128("1.0"),
                          Decimal128("0.5000000000000000000000000000000001"),
                          Decimal128("1.499999999999999999999999999999999")]:
                assert database.command({"dropDatabase": value}) == {"ok": 1.0}
            for value in [0, 2, -1, 2**32+1, -(2**32)+1, 0.9, 2.0, float("nan"),
                          float("inf"), Decimal128("0.5"), Decimal128("1.5"),
                          Decimal128("1.999999999999999999999999999999999"),
                          Decimal128("NaN"), Decimal128("Infinity")]:
                assert error_code(database, {"dropDatabase": value}) == 5255100
            for value in [True, False, "1", {}, []]:
                assert error_code(database, {"dropDatabase": value}) == 14
            assert error_code(database, {"dropDatabase": None}) == 40414
            assert error_code(connection.admin, {"dropDatabase": 1}) == 20
            for name in ["a", "b", "c"]:
                database[name].insert_many([{"_id": i} for i in range(3)])
            identity = uuid_for(database, "a")
            cursor = database.command({"find": "a", "batchSize": 1})["cursor"]
            deferred = database.command({"find": "b", "filter": {"_id": 1}, "batchSize": 0})["cursor"]
            catalog = database.command({"listCollections": 1, "cursor": {"batchSize": 0}})["cursor"]
            connection.database_drop_other.keep.insert_one({"_id": 100})
            assert database.command({"dropDatabase": 1, "apiVersion": "1", "apiStrict": True}) == {"ok": 1.0}
            assert list(database.list_collections()) == []
            assert list(database.a.find()) == []
            database.a.insert_one({"_id": 99})
            assert uuid_for(database, "a") != identity
            killed(database, cursor["id"], "a")
            killed(database, deferred["id"], "b")
            previous = exhausted(database, catalog, "$cmd.listCollections")
            assert sorted(row["name"] for row in previous) == ["a", "b", "c"]
            assert next(row for row in previous if row["name"] == "a")["info"]["uuid"] == identity
            assert connection.database_drop_other.keep.find_one() == {"_id": 100}
            connection.database_drop_other.keep.rename("renamed")
            connection.admin.command({"renameCollection": "database_drop_other.renamed",
                                      "to": "database_drop.b"})
            assert database.b.find_one() == {"_id": 100}
            connection.drop_database(database)
            connection.drop_database(database)
            database.a.insert_one({"_id": 101})
            assert list(database.list_collection_names()) == ["a"]
            summaries.append(list(database.a.find()))
    assert summaries[0] == summaries[1]
    return len(summaries)
