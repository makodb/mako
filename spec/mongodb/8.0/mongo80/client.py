"""libmongoc 2.6.1 obligations for calls on fresh standalone collections."""

from dataclasses import dataclass

from .histories import seed
from .terms import Bind, Contains, Kind, Long, Number, Ref
from . import query, writes


@dataclass(frozen=True)
class Call:
    rules: tuple[str, ...]
    command: str
    request: dict
    expect: Contains


@dataclass(frozen=True)
class ClientHistory:
    name: str
    steps: tuple[Call, ...]


def event(command):
    return {"name": next(iter(command)), "database": "contract", "command": Contains(command)}


class Client:
    """Derive C results and command-started events from abstract operations."""

    def __init__(self, name):
        self.name = name
        self.collection = "c_" + name
        self.calls = []
        self.data = {}

    def finish(self):
        return ClientHistory("driver-" + self.name, tuple(self.calls))

    def call(self, api, args, rules, commands, *, success=True, **result):
        request = {"api": "mongoc_collection_" + api, "collection": self.collection, **args}
        events = [event(cmd) for cmd in commands]
        if events:
            rules = (*rules, "client.monitor")
        expect = Contains({"events": events, "success": success, **result},
                          ("error",) if success else ())
        self.calls.append(Call(rules, next(iter(commands[0])) if commands else "update",
                               request, expect))

    def insert(self, docs, many=False, ordered=None):
        cmd = {"insert": self.collection, "documents": docs}
        args = {"documents": docs} if many else {"document": docs[0]}
        if ordered is not None:
            cmd["ordered"] = ordered
            args["opts"] = {"ordered": ordered}
        result = writes.insert(self.data, cmd, set()).fields
        reply = {"insertedCount": result["n"].value}
        rules = ("client.batch" if many else "client.insert",)
        errors = result.get("writeErrors")
        options = {}
        if errors:
            rules += ("client.write_error",)
            reply["writeErrors"] = errors
            options["error"] = Contains({"domain": "server", "code": 11000, "message": Kind.NONEMPTY})
        elif not many:
            reply["insertedId"] = docs[0]["_id"]
        if many:
            cmd.setdefault("ordered", True)
        self.call("insert_many" if many else "insert_one", args, rules, [cmd],
                  reply=Contains(reply, ("insertedId",) if errors else ()),
                  success=not errors, **options)

    def update(self, selector, update, *, many=False, upsert=False):
        op = {"q": selector, "u": update}
        args = {"filter": selector, "update": update}
        if many:
            op["multi"] = True
        if upsert:
            op["upsert"] = True
            args["opts"] = {"upsert": True}
        cmd = {"update": self.collection, "updates": [op]}
        result = writes.update(self.data, cmd, set()).fields
        inserted = result.get("upserted", [])
        reply = {"matchedCount": result["n"].value - len(inserted),
                 "modifiedCount": result["nModified"].value, "upsertedCount": len(inserted)}
        if inserted:
            reply["upsertedId"] = inserted[0].fields["_id"]
        cmd["updates"] = [Contains(op)]
        self.call("update_many" if many else "update_one", args, ("client.update",), [cmd],
                  reply=Contains(reply, () if inserted else ("upsertedId",)))

    def delete(self, selector, many=False):
        op = {"q": selector, "limit": 0 if many else 1}
        cmd = {"delete": self.collection, "deletes": [op]}
        result = writes.delete(self.data, cmd, set()).fields
        cmd["deletes"] = [Contains(op)]
        self.call("delete_many" if many else "delete_one", {"filter": selector},
                  ("client.delete",), [cmd], reply=Contains({"deletedCount": result["n"].value}))

    def find(self, selector, **opts):
        rows = query.select(list(self.data.values()), {"filter": selector, **opts}, set())
        cmds = [{"find": self.collection, "filter": selector, **opts}]
        rules = ("client.find",)
        if size := opts.get("batchSize"):
            cmds[0]["batchSize"] = Number(size, True)
            for _ in range(size, len(rows), size):
                cmds.append({"getMore": Kind.LIVE_CURSOR, "collection": self.collection,
                             "batchSize": Long(size)})
            rules += ("client.more",)
        self.call("find_with_opts", {"filter": selector, "opts": opts}, rules, cmds, rows=rows)

    def count(self, selector, **opts):
        match = query.predicate(selector, set())
        rows = [r for r in self.data.values() if match(r)]
        stages = [{"$match": selector}]
        if "skip" in opts:
            stages.append({"$skip": opts["skip"]})
            rows = rows[opts["skip"]:]
        if "limit" in opts:
            stages.append({"$limit": opts["limit"]})
            rows = rows[:opts["limit"]]
        stages.append({"$group": {"_id": 1, "n": {"$sum": 1}}})
        self.call("count_documents", {"filter": selector, "opts": opts}, ("client.count",),
                  [{"aggregate": self.collection, "pipeline": stages, "cursor": {}}],
                  count=Long(len(rows)))


def histories():
    c = Client("identity")
    doc = {"tag": "generated"}
    sent = {"_id": Bind("created", Kind.OBJECT_ID), **doc}
    c.call("insert_one", {"document": doc}, ("client.oid",),
           [{"insert": c.collection, "documents": [sent]}],
           reply=Contains({"insertedCount": 1, "insertedId": Ref("created")}))
    c.call("find_with_opts", {"filter": doc}, ("client.find", "client.oid"),
           [{"find": c.collection, "filter": doc}], rows=[{"_id": Ref("created"), **doc}])
    yield c.finish()

    c = Client("changes")
    c.insert([{"_id": 1, "v": 3}])
    c.insert([{"_id": 1, "v": 4}])
    c.update({"_id": 1}, {"$set": {"v": 3}})
    c.update({"_id": 2}, {"$set": {"v": 3}}, upsert=True)
    c.update({"v": 3}, {"$inc": {"v": 1}}, many=True)
    c.find({}, sort={"_id": -1})
    c.delete({"_id": 1})
    c.delete({"v": 4}, many=True)
    c.find({})
    yield c.finish()

    c = Client("batch")
    c.insert(seed(), many=True)
    c.find({}, sort={"_id": 1}, batchSize=2, projection={"v": 1})
    c.count({"group": 1}, skip=1, limit=1)
    c.count({"_id": 99})
    c.insert([{"_id": 7}, {"_id": 2}, {"_id": 8}], many=True, ordered=False)
    c.find({}, sort={"_id": 1})
    yield c.finish()

    c = Client("invalid")
    c.insert([{"_id": 1, "preserved": True}])
    for api, change in (("update_one", {"plain": 1}), ("replace_one", {"$set": {"x": 1}})):
        c.call(api, {"filter": {"_id": 1}, "update": change}, ("client.invalid",), [],
               success=False, error=Contains({"domain": "command", "invalidArgument": True,
                                              "message": Kind.NONEMPTY}))
    c.find({"_id": 1})
    yield c.finish()
