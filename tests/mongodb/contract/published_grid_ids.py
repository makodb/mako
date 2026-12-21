"""Cross-check the complete published GridFS literal-id programs."""

from base64 import b64decode
import json

from examples import implies
from mongo80 import grid_ids
from mongo80.terms import Binary, BsonLimit, Millis, ObjectId
from unified import eligible


SUITE = "gridfs/unified/queries-use-eq"
SPEC = "drivers/gridfs/tests/queries-use-eq.json"
DATABASE = "gridfs-tests"
COLLECTIONS = ("fs.files", "fs.chunks")


def decode(value):
    if type(value) is list:
        return [decode(v) for v in value]
    if type(value) is not dict:
        return value
    if set(value) == {"$oid"}:
        data = bytes.fromhex(value["$oid"])
        if len(data) != 12:
            raise ValueError("invalid GridFS identity")
        return ObjectId(data)
    if set(value) == {"$binary"}:
        binary = value["$binary"]
        if set(binary) != {"base64", "subType"} or binary["subType"] != "00":
            raise ValueError("unknown chunk format")
        return Binary(b64decode(binary["base64"], validate=True))
    if value == {"$date": "1970-01-01T00:00:00.000Z"}:
        return Millis(0)
    if value == {"$minKey": 1} and type(value["$minKey"]) is int:
        return BsonLimit.MIN_KEY
    return {k: decode(v) for k, v in value.items()}


def namespace(item):
    if set(item) != {"databaseName", "collectionName", "documents"} or item["databaseName"] != DATABASE:
        raise ValueError("unexpected GridFS namespace")
    return COLLECTIONS.index(item["collectionName"])


def verify(data):
    entities = [{"client": {"id": "client0", "observeEvents": ["commandStartedEvent"]}},
                {"database": {"id": "database0", "client": "client0", "databaseName": DATABASE}},
                {"bucket": {"id": "bucket0", "database": "database0"}}]
    entities.extend({"collection": {"id": "bucket0_" + name[3:] + "_collection", "database": "database0",
                                    "collectionName": name}} for name in COLLECTIONS)
    if data["schemaVersion"] != "1.1" or data["createEntities"] != entities:
        raise ValueError("unreviewed GridFS entities")
    for index, (test, case) in enumerate(zip(data["tests"], grid_ids.CASES, strict=True)):
        if ("single" not in eligible(data, test)["ordinary"]
                or set(test) - {"description", "operations", "expectEvents", "outcome"}):
            raise ValueError("unreviewed GridFS program")
        plan = case.compile()
        bucket, files, chunks, *calls, after_files, after_chunks, _ = plan.steps
        prefix = bucket.request["opts"]["bucketName"]
        names = [prefix + name[2:] for name in COLLECTIONS]
        for i, (initial, seed) in enumerate(zip(data["initialData"], (files, chunks), strict=True)):
            if (namespace(initial) != i or seed.request["collection"] != names[i]
                    or seed.request["documents"] != decode(initial["documents"])):
                raise ValueError("unreviewed GridFS seed")
        operation, = test["operations"]
        body = {"name": case.operation, "object": "bucket0"}
        first = calls[0]
        if case.operation == "rename":
            args = {"id": first.request["filter"]["_id"]["$eq"],
                    "newFilename": first.request["update"]["$set"]["filename"]}
            checked = ["renameUpdateOnly"]
        else:
            args = {"id": first.request["id"]}
            checked = ["bucketCall"]
        body["arguments"] = args
        if case.missing:
            body["expectError"] = {"isClientError" if case.operation == "download" else "isError": True}
            if case.operation == "rename":
                # No C bucket method. Zero matches and unchanged storage
                # cannot establish the helper-level error assertion.
                if first.expect.fields["reply"].fields["matchedCount"] != 0:
                    raise ValueError("missing rename matched a document")
                checked.append("zeroMatches")
            else:
                error = first.expect.fields["error"].fields
                if first.expect.fields["success"] or (error["domain"], error["kind"]) != ("gridfs", "file"):
                    raise ValueError("missing GridFS file must fail locally")
                checked.append("missingFile")
        elif case.operation == "download":
            payload = b"".join(c.expect.fields["data"].data for c in calls if "data" in c.expect.fields)
            body["expectResult"] = {"$$matchesHexBytes": payload.hex()}
            checked.append("downloadBytes")
        if decode(operation) != body:
            raise ValueError("unreviewed GridFS operation or result")
        if not case.missing:
            observer, = test["expectEvents"]
            if observer["client"] != "client0" or set(observer) != {"client", "events"}:
                raise ValueError("unknown GridFS observer")
            events = [e for c in calls for e in c.expect.fields["events"]]
            for raw, expected in zip(observer["events"], events, strict=True):
                if set(raw) != {"commandStartedEvent"} or set(raw["commandStartedEvent"]) != {"command"}:
                    raise ValueError("unreviewed GridFS event")
                command = decode(raw["commandStartedEvent"]["command"])
                verb = next(iter(command))
                command[verb] = names[COLLECTIONS.index(command[verb])]
                if verb != expected["name"] or expected["database"] != "contract":
                    raise ValueError("unexpected GridFS command")
                implies(command, expected["command"], plan.name)
            checked.append("commandEvents")
        elif "expectEvents" in test:
            raise ValueError("unexpected missing-file events")
        outcomes = test.get("outcome", [])
        if bool(outcomes) != (case.operation != "download"):
            raise ValueError("unreviewed GridFS outcome")
        for result in outcomes:
            i = namespace(result)
            read = (after_files, after_chunks)[i]
            if (read.request["collection"] != names[i] or read.expect.fields["rows"] != decode(result["documents"])):
                raise ValueError("unexpected GridFS outcome")
            checked.append(COLLECTIONS[i])
        yield {"suite": SUITE, "testIndex": index, "status": "checked", "history": plan.name, "assertions": checked}


def extract(root, docs):
    path = root / "src/libmongoc/tests/json" / (SUITE + ".json")
    data = json.loads(path.read_text())
    if data != json.loads(docs[SPEC]):
        raise ValueError("GridFS driver examples and specifications require reconciliation")
    yield from verify(data)
