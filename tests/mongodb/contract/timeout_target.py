"""Private PyMongo CSOT witnesses. Never retain large command bodies."""

from mongo80 import timeout_prose as model
from mongo80.terms import Violation, same_pattern
import pool_target


def listener():
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.events = []
            self.batches = []

        def started(self, event):
            name = event.command_name
            cmd = event.command
            if name == "insert":
                ns = event.database_name + "." + cmd[name]
                self.batches.append(len(cmd["documents"]))
            elif name == "bulkWrite":
                namespaces = cmd["nsInfo"]
                ns = namespaces[0]["ns"] if len(namespaces) == 1 else None
                self.batches.append(len(cmd["ops"]))
            else:
                ns = None
            budget = cmd.get("maxTimeMS")
            self.events.append({"command": name, "database": event.database_name, "namespace": ns,
                                "maxTimeMS": int(budget) if isinstance(budget, int) and type(budget) is not bool else None})

        def succeeded(self, event):
            pass

        failed = succeeded

    return Commands()


def batches(port, req):
    if (type(port) is not int or not 0 < port < 65536
            or not any(same_pattern(req, model.batches(flag).steps[0].request) for flag in (True, False))):
        raise ValueError("unreviewed timeout batch schedule")
    from pymongo import InsertOne, MongoClient
    from pymongo.errors import ClientBulkWriteException, PyMongoError

    options = {**req["options"], "directConnection": True, "serverSelectionTimeoutMS": 6000}
    events = listener()
    with MongoClient("127.0.0.1", port, event_listeners=[listener()], **options) as internal:
        db = internal[req["database"]]
        db.drop_collection(req["collection"])
        control = pool_target.Control(internal, req)
        control.enable(True)
        try:
            hello = internal.admin.command("hello")
            sizes = [hello["maxBsonObjectSize"], hello["maxMessageSizeBytes"]]
            if sizes != [model.BSON, model.MESSAGE]:
                raise Violation("unexpected size limits on the private reference server")
            with MongoClient("127.0.0.1", port, event_listeners=[events], timeoutMS=req["timeoutMS"],
                             **options) as client:
                content = "b" * req["size"]
                documents = [{"a": content} for _ in range(req["count"])]
                bulk = req["command"] == "bulkWrite"
                if bulk:
                    namespace = req["database"] + "." + req["collection"]
                    models = [InsertOne(d, namespace=namespace) for d in documents]
                timed_out = False
                exception = {}
                try:
                    if bulk:
                        client.bulk_write(models)
                    else:
                        client[req["database"]][req["collection"]].insert_many(documents)
                except ClientBulkWriteException as error:
                    # With a completed first result the bulk API must retain
                    # both that result and the underlying top-level error.
                    nested = error.error
                    partial = error.partial_result
                    timed_out = isinstance(nested, PyMongoError) and nested.timeout
                    exception["bulkError"] = {"outerTimeoutFlag": error.timeout,
                                              "nestedTimeoutInMessage": bool(nested) and str(nested) in str(error),
                                              "inserted": partial.inserted_count if partial else None,
                                              "writeErrors": len(error.write_errors or ()),
                                              "concernErrors": len(error.write_concern_errors or ())}
                except PyMongoError as error:
                    timed_out = error.timeout
        finally:
            control.enable(False)
    sent = [e["maxTimeMS"] for e in events.events]
    reduced = len(sent) == 2 and all(type(n) is int for n in sent) and sent[1] < sent[0]
    return {**control.results, **exception, "limits": sizes, "timeout": timed_out, "models": sum(events.batches),
            "decreasing": reduced, "events": events.events}


def measurement(plan, result):
    data = {k: v for k, v in result.items() if k not in ("install", "off")}
    return {"history": plan.name, "entries": int(result["off"]["count"] - result["install"]["count"]),
            "sample": data}


def summarize(records, observed):
    from mongo80.terms import check
    planned = [(name, step) for name, _, step in observed if {model.INSERT, model.BULK}.intersection(step.rules)]
    if type(records) is not list or len(records) != len(planned):
        raise ValueError("missing or extra operation timeout observations")
    for row, (name, step) in zip(records, planned, strict=True):
        if (type(row) is not dict or set(row) != {"history", "entries", "sample"}
                or row["history"] != name or type(row["sample"]) is not dict
                or type(row["entries"]) is not int or row["entries"] != 2):
            raise ValueError("invalid operation timeout observation")
        try:
            check({k: v for k, v in step.expect.items() if k not in ("install", "off")}, row["sample"], {})
        except Violation as error:
            raise ValueError("unverified operation timeout observation") from error
        first, last = [e["maxTimeMS"] for e in row["sample"]["events"]]
        if type(first) is not int or type(last) is not int or last >= first:
            raise ValueError("second batch must have a smaller time budget")
    return records


def selection_summary(records, tasks, observed):
    from mongo80.terms import check
    plans = {p.name: p for p in tasks if getattr(p, "suite", None) == model.SELECTION}
    passed = {name for name, _, _ in observed if name in plans}
    seen = set()
    for row in records:
        if (type(row) is not dict or set(row) != {"history", "sample"} or row["history"] not in plans
                or row["history"] in seen):
            raise ValueError("unexpected selection deadline observation")
        name, data = row["history"], row["sample"]
        seen.add(name)
        if (type(data) is not dict or set(data) != set(plans[name].steps[0].expect)
                or any(type(data[k]) is not bool for k in ("localNameError", "serverSelectionTimeout", "controlPing"))
                or any(type(data[k]) is not int or data[k] < 0 for k in ("elapsedUS", "pingStarts"))):
            raise ValueError("invalid selection deadline sample")
        try:
            check(plans[name].steps[0].expect, data, {})
            matched = True
        except Violation:
            matched = False
        if matched != (name in passed):
            raise ValueError("selection deadline disagrees with the step verdict")
    if passed - seen:
        raise ValueError("missing selection deadline observations")
    return records
