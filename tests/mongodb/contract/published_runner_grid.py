"""Check the unified GridFS examples against generated C stream programs."""

from examples import require_success
from mongo80 import runner_grid as model
from mongo80.terms import Bind, Kind, Long, Ref
from published_grid_ids import COLLECTIONS, DATABASE, decode, namespace
from published_runner import series
from unified import eligible


SUITE = "poc-gridfs"
BUCKET = "bucket0"
FILES, CHUNKS = ("bucket0_" + name[3:] + "_collection" for name in COLLECTIONS)


def setup(data, plan):
    entities = [{"client": {"id": "client0"}},
                {"database": {"id": "database0", "client": "client0", "databaseName": DATABASE}},
                {"bucket": {"id": BUCKET, "database": "database0"}}]
    entities.extend({"collection": {"id": actor, "database": "database0", "collectionName": name}}
                    for actor, name in zip((FILES, CHUNKS), COLLECTIONS, strict=True))
    if data["schemaVersion"] != "1.0" or data["createEntities"] != entities:
        raise ValueError("unrecognized GridFS runner actors")
    bucket, files, chunks = plan.steps[:3]
    prefix = bucket.request["opts"]["bucketName"]
    names = [prefix + name[2:] for name in COLLECTIONS]
    for item, step in zip(data["initialData"], (files, chunks), strict=True):
        i = namespace(item)
        require_success(step)
        if step.request["collection"] != names[i] or decode(item["documents"]) != step.request["documents"]:
            raise ValueError("unreviewed bucket fixture")
    return names


def find(call, name, actor, expected):
    require_success(call)
    if call.request["collection"] != name or call.request["api"] != "mongoc_collection_find_with_opts":
        raise ValueError("wrong upload verification collection")
    args = {"filter": call.request["filter"], **call.request["opts"]}
    return {"name": "find", "object": actor, "arguments": args, "expectResult": expected}


def upload(calls, names):
    opened, write, closed, status, destroy, file, chunks = calls
    for step in calls:
        require_success(step)
    identity = opened.expect.fields["id"]
    source = write.request["data"].data
    if (identity != Bind("oid0", Kind.OBJECT_ID) or write.expect.fields["count"] != Long(len(source))
            or closed.expect.fields["status"] != 0 or status.expect.fields["hasError"]):
        raise ValueError("incomplete generated upload")
    args = {"filename": opened.request["filename"], "source": {"$$hexBytes": source.hex()}, **opened.request["opts"]}
    op = {"name": "upload", "object": BUCKET, "arguments": args, "expectResult": {"$$type": "objectId"},
          "saveResultAsEntity": identity.name}
    row, = file.expect.fields["rows"]
    stored = closed.expect.fields["events"][-1]["command"].fields["documents"][0]
    stamp = row.fields["uploadDate"]
    reference = Ref(identity.name, identity.kind)
    if (row.fields["_id"] != reference or "md5" not in row.absent or type(stamp) is not Ref
            or stamp.kind is not Kind.WALL_TIME or stored.fields["uploadDate"] != Bind(stamp.name, stamp.kind)):
        raise ValueError("unbound uploaded file")
    match = {"$$matchesEntity": identity.name}
    document = {"_id": match, "length": int(row.fields["length"]), "chunkSize": row.fields["chunkSize"],
                "uploadDate": {"$$type": "date"}, "md5": {"$$unsetOrMatches": "283d4fea5dded59cf837d3047328f5af"},
                "filename": row.fields["filename"]}
    parts = []
    for part in chunks.expect.fields["rows"]:
        if part.fields["files_id"] != reference or part.fields["_id"] is not Kind.OBJECT_ID:
            raise ValueError("unbound generated chunk")
        parts.append({"_id": {"$$type": "objectId"}, "files_id": match, "n": part.fields["n"],
                      "data": part.fields["data"]})
    return [op, find(file, names[0], FILES, [document]), find(chunks, names[1], CHUNKS, parts)]


def download(calls, names):
    ops = []
    checked = []
    if calls[0].command == "delete":
        delete, *calls = calls
        require_success(delete)
        if delete.request["collection"] != names[1]:
            raise ValueError("damage must target chunks")
        count = delete.expect.fields["reply"].fields["deletedCount"]
        ops.append({"name": "deleteOne", "object": CHUNKS, "arguments": {"filter": delete.request["filter"]},
                    "expectResult": {"deletedCount": count}})
        checked.append("deletedCount")
    opened = calls[0]
    op = {"name": "download", "object": BUCKET, "arguments": {"id": opened.request["id"]}}
    if not opened.expect.fields["success"]:
        if len(calls) != 1 or opened.expect.fields["error"].fields["kind"] != "file":
            raise ValueError("wrong missing file error")
        op["expectError"] = {"isError": True}
        checked.append("missingFile")
    elif checked:
        _, read, status, _ = calls
        if (read.expect.fields["success"] or read.expect.fields["count"] != Long(-1)
                or "data" not in read.expect.absent or not status.expect.fields["hasError"]
                or status.expect.fields["error"].fields["kind"] != "chunk"):
            raise ValueError("expected missing chunk after successful lookup")
        op["expectError"] = {"isError": True}
        checked.append("missingChunk")
    else:
        for step in calls:
            require_success(step)
        raw = b"".join(s.expect.fields["data"].data for s in calls if "data" in s.expect.fields)
        op["expectResult"] = {"$$matchesHexBytes": raw.hex()}
        checked.append("downloadBytes")
    return [*ops, op], checked


def extract(root):
    data = series(SUITE, root)
    for i, test in enumerate(data["tests"]):
        plan = model.program(i)
        names = setup(data, plan)
        gate = eligible(data, test)
        if (gate["gate"] != "candidate" or "single" not in gate["ordinary"]
                or set(test) != ({"description", "operations", "outcome"} if i == 0 else {"description", "operations"})):
            raise ValueError("unrecognized runner bucket conditions")
        calls = plan.steps[3:-1]
        if i == 0:
            delete, *reads = calls
            require_success(delete)
            ops = [{"name": "delete", "object": BUCKET, "arguments": {"id": delete.request["id"]}}]
            checked = ["bucketDelete"]
            for item, read in zip(test["outcome"], reads, strict=True):
                j = namespace(item)
                require_success(read)
                if (read.request["collection"] != names[j] or read.request["filter"] != {}
                        or read.expect.fields["rows"] != decode(item["documents"])):
                    raise ValueError("wrong bucket delete outcome")
                checked.append(COLLECTIONS[j])
        elif i == 4:
            ops = upload(calls, names)
            checked = ["generatedId", "uploadedDocuments"]
        else:
            ops, checked = download(calls, names)
        if decode(test["operations"]) != ops:
            raise ValueError("runner bucket operations or results changed")
        yield {"suite": "unified/" + SUITE, "testIndex": i, "history": plan.name, "status": "checked",
               "assertions": checked}
