"""Run the GridFS timeout checks against newly created private buckets."""

import json
import time

from mongo80 import timeout_gridfs as model
from mongo80.terms import Violation, check, same_pattern
import pool_target


def listener():
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.finds = []
            self.commands = []

        def started(self, event):
            if event.command_name in ("find", "getMore", "insert", "delete", "update", "createIndexes"):
                self.commands.append(event.command_name)
            if event.command_name == "find":
                self.finds.append(event.database_name + "." + event.command["find"])

        def succeeded(self, event):
            pass

        failed = succeeded

    return Commands()


def expiration(port, req):
    """Cross the deadline with an application pause, without delaying the server."""
    from gridfs import GridFSBucket
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    options = {**req["options"], "directConnection": True, "serverSelectionTimeoutMS": 6000}
    action = req["action"]
    events = listener()
    with MongoClient("127.0.0.1", port, event_listeners=[listener()], **options) as internal:
        db = internal[req["database"]]
        for name in req["collections"]:
            db.drop_collection(name)
            db.create_collection(name)
        bucket = GridFSBucket(db)
        if action == "read":
            payload = bytes(req["contents"])
            file_id = bucket.upload_from_stream(req["filename"], payload, chunk_size_bytes=req["chunkSizeBytes"])
            with bucket.open_download_stream(file_id) as stream:
                if stream.read() != payload:
                    raise Violation("GridFS fixture must be readable before timing starts")

        with MongoClient("127.0.0.1", port, event_listeners=[events], timeoutMS=req["timeoutMS"], **options) as client:
            args = {"chunk_size_bytes": req["chunkSizeBytes"]} if "chunkSizeBytes" in req else {}
            bucket = GridFSBucket(client[req["database"]], **args)
            if action == "read":
                stream = bucket.open_download_stream(file_id)
                operation = stream.read
            else:
                stream = bucket.open_upload_stream(req["filename"])
                stream.write(bytes(req["bytes"]))
                operation = stream.abort if action == "abort" else stream.close
            events.commands.clear()
            begin = time.monotonic_ns()
            time.sleep(req["idleMS"] / 1000)
            result = "success"
            start = time.monotonic_ns()
            try:
                operation()
            except PyMongoError as error:
                result = "timeout" if error.timeout else "other"
            elapsed = (time.monotonic_ns() - start + 999) // 1000
            commands = list(events.commands)
            if action == "read":
                stream.close()
        idle = (start - begin) // 1000
        return {"result": result, "elapsedUS": elapsed, "commands": commands, "idleUS": idle,
                "expired": idle >= req["timeoutMS"] * 1000, "control": internal.admin.command("ping").get("ok") == 1}


def observe(ports, req):
    if (type(ports) is not tuple or len(ports) not in (1, 2)
            or any(type(p) is not int or not 0 < p < 65536 for p in ports)
            or not any(same_pattern(req, p.steps[0].request) for p in model.histories())):
        raise ValueError("unreviewed GridFS timeout schedule")
    if "idleMS" in req:
        if len(ports) != 1:
            raise ValueError("standalone GridFS lifetime probe")
        return expiration(ports[0], req)
    from bson import json_util
    from gridfs import GridFSBucket
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    options = {**req["options"], "directConnection": len(ports) == 1, "serverSelectionTimeoutMS": 6000}
    read = req["action"] == "read"
    events = listener()
    with MongoClient("127.0.0.1", ports[0], event_listeners=[listener()], **options) as internal:
        setup = internal[req["database"]]
        for name in req["collections"]:
            setup.drop_collection(name)
            setup.create_collection(name)
        control = pool_target.Control(internal, req)
        if read:
            file = json_util.loads(json.dumps(req["file"]))
            setup[req["collections"][0]].insert_one(file)
        else:
            control.enable(True)
        try:
            with MongoClient("127.0.0.1", ports[0], event_listeners=[events],
                             timeoutMS=req["timeoutMS"], **options) as client:
                bucket_options = {"chunk_size_bytes": req["chunkSizeBytes"]} if "chunkSizeBytes" in req else {}
                bucket = GridFSBucket(client[req["database"]], **bucket_options)
                start = time.monotonic_ns()
                if read:
                    stream = bucket.open_download_stream(file["_id"])
                    control.enable(True)
                    operation = stream.read
                else:
                    stream = bucket.open_upload_stream(req["filename"])
                    stream.write(bytes(req["bytes"]))
                    operation = stream.abort if req["action"] == "abort" else stream.close
                timeout = False
                try:
                    operation()
                except PyMongoError as error:
                    timeout = error.timeout
                elapsed = (time.monotonic_ns() - start + 999) // 1000
                sample = {"opened": stream is not None, "timeout": timeout, "elapsedUS": elapsed}
                if read:
                    sample["finds"] = list(events.finds)
                    stream.close()
        finally:
            if "install" in control.results:
                control.enable(False)
        before, after = control.results["install"], control.results["off"]
        return {"enabled": before.get("ok") == 1, "disabled": after.get("ok") == 1,
                "faults": int(after["count"]) - int(before["count"]), **sample}


def summarize(records, tasks, observed):
    plans = {p.name: p for p in tasks if getattr(p, "suite", None) == model.SUITE}
    passed = {name for name, _, _ in observed if name in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected GridFS deadline observation")
        name = row["history"]
        seen.add(name)
        data, expected = row["sample"], plans[name].steps[0].expect
        if type(data) is not dict or set(data) != set(expected):
            raise ValueError("wrong GridFS sample fields")
        if "idleUS" in data:
            if (any(type(data[k]) is not int or data[k] < 0 for k in ("idleUS", "elapsedUS"))
                    or data["expired"] is not (data["idleUS"] >= plans[name].steps[0].request["timeoutMS"] * 1000)
                    or data["result"] not in ("success", "timeout", "other") or type(data["control"]) is not bool
                    or type(data["commands"]) is not list
                    or any(c not in ("find", "getMore", "insert", "delete", "update", "createIndexes")
                           for c in data["commands"])):
                raise ValueError("invalid lifetime sample")
        elif (any(type(data[k]) is not bool for k in ("enabled", "disabled", "timeout", "opened"))
                or any(type(data[k]) is not int or data[k] < 0 for k in ("elapsedUS", "faults"))
                or "finds" in data and (type(data["finds"]) is not list
                                        or any(s not in expected["finds"] for s in data["finds"]))):
            raise ValueError("invalid GridFS sample")
        try:
            check(plans[name].steps[0].expect, row["sample"], {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("GridFS deadline observation disagrees with verdict")
    if passed - seen:
        raise ValueError("missing GridFS deadline observation")
    return records
