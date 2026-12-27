"""Access to raw command failures through collection APIs and a database cursor."""

from copy import deepcopy
from dataclasses import dataclass, replace

from . import aggregation, collection_bulk, estimated, merge
from .client import Call, Client, ClientHistory, event, example_call
from .model import Model
from .terms import Contains, Kind, Long, Step, fail, require


METHODS = {"insertOne": "mongoc_collection_insert_one", "updateOne": "mongoc_collection_update_one",
           "deleteOne": "mongoc_collection_delete_one", "bulkWrite": "mongoc_bulk_operation_execute"}
APIS = tuple(METHODS.values())


def duplicate(collection, target, vector):
    require(set(vector) == {"documents", "pipeline"}, "merge error inputs only")
    source, terminal = deepcopy(vector["pipeline"])
    require(terminal == {"$merge": {"into": "test", "whenMatched": "fail"}}, "isolated merge collision")
    terminal["$merge"]["into"] = collection
    target.catalog.exists = True
    rows = aggregation.database([source], set())
    success, after, exists = merge.apply(rows, terminal["$merge"], target.catalog, target.data, False, set())
    require(not success and exists and target.data == after and len(rows) == 1, "no writes before failure")
    identifier = rows[0]["_id"]
    require(identifier in after, "existing primary key")
    error = Contains({**fail(11000).fields, "keyPattern": {"_id": 1}, "keyValue": {"_id": identifier}})
    return {"aggregate": 1, "pipeline": [source, terminal], "cursor": {}}, error


def cursor(vector):
    c = Client("merge_collision")
    c.insert(vector["documents"], many=True)
    cmd, error = duplicate(c.collection, c, vector)
    req = {"api": "mongoc_database_aggregate", "collection": "unused", "pipeline": cmd["pipeline"], "opts": {}}
    issue = Contains({"domain": "server", "code": 11000, "message": Kind.NONEMPTY})
    expect = Contains({"events": [event(cmd)], "success": False, "error": issue, "errorReply": error, "rows": []})
    c.calls.append(Call(("client.monitor", "client.merge_collision"), "aggregate", req, expect))
    c.find({}, sort={"_id": 1})
    return c.finish()


def wire(vector):
    m = Model("merge_collision", "merge_collision")
    m.issue({"insert": m.collection, "documents": vector["documents"]})
    cmd, error = duplicate(m.collection, m.state, vector)
    m.steps.append(Step(("wire.frame", "wire.body", "merge.collision"), {**cmd, "$db": m.database}, error))
    m.issue({"find": m.collection, "sort": {"_id": 1}})
    return m.finish()


@dataclass(frozen=True)
class Case:
    method: str

    @property
    def name(self):
        return "response_" + self.method

    @property
    def rules(self):
        return ("client.write_peer_reply",)

    def hello(self):
        return estimated.Case(False).hello()

    def arguments(self):
        args = {"filter": {"_id": 1}}
        if self.method == "updateOne":
            args["update"] = {"$set": {"x": 1}}
        elif self.method == "insertOne":
            args = {"document": {"_id": 1}}
        elif self.method == "bulkWrite":
            args = {"requests": [{"insertOne": {"document": {"_id": 1}}}]}
        else:
            require(self.method == "deleteOne", "published write error method")
        return args

    def compile(self):
        response = {"ok": 0.0, "code": 8, "errmsg": "contract write failure"}
        reply = Contains({"errorReplies": [deepcopy(response)]})
        args = self.arguments()
        if self.method == "bulkWrite":
            create, prefix = collection_bulk.CREATE, collection_bulk.PREFIX
            doc = args["requests"][0]["insertOne"]["document"]
            started = event({"insert": self.name, "documents": [doc], "ordered": True})

            def local(api, fields, **opts):
                return Call(self.rules, None, {"api": api, **opts}, Contains({"events": [], **fields}, ("error",)))

            steps = (local(create, {"created": True}, collection=self.name, opts={}),
                     local(prefix + "insert_with_opts", {"queued": True}, document=doc, opts={}),
                     Call(self.rules, "insert", {"api": METHODS[self.method]},
                          Contains({"events": [started], "server": Long(0), "code": 8, "message": Kind.NONEMPTY,
                                    "invalidArgument": False, "reply": reply})),
                     local(prefix + "destroy", {}))
        else:
            c = Client(self.name)
            example_call(c, self.method, args)
            [op] = c.calls
            issue = Contains({"domain": "server", "code": 8, "message": Kind.NONEMPTY})
            required = {"success": False, "events": op.expect.fields["events"], "reply": reply, "error": issue}
            steps = (replace(op, rules=self.rules, expect=Contains(required)),)
        return ClientHistory(self.name, steps, retry_writes=True), (response,)


CASES = tuple(Case(name) for name in METHODS)
