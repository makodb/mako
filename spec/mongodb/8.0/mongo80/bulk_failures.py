"""Published client bulk errors. The peer scripts have no storage dependency."""

from copy import deepcopy
from dataclasses import dataclass, replace

from . import bulk, bulk_client, estimated
from .client import Call, Client, ClientHistory
from .terms import Bind, Contains, Kind, Long, require


API = "mongoc_bulkwrite_execute"
SUITE = "client-bulkWrite-errors"
REPLY = "client-bulkWrite-errorResponse"
CONCERN = {"code": 91, "errmsg": "Replication is being shut down"}


def local(args):
    fields = {"models", "verboseResults", "ordered", "writeConcern"}
    require(type(args["models"]) is list and set(args) <= fields, "bulk validation arguments")
    if not args["models"]:
        message = "cannot do `bulkWrite` with no models"
    else:
        require(args.get("writeConcern") == {"w": 0} and type(args["writeConcern"]["w"]) is int,
                "unacknowledged bulk")
        for model in args["models"]:
            bulk_client.translate(model, {})
        if args.get("verboseResults") is True:
            message = "Cannot request unacknowledged write concern and verbose results."
        else:
            require(args.get("ordered", True) is True, "incompatible unacknowledged option")
            message = "Cannot request unacknowledged write concern and ordered writes."
    failure = Contains({"topLevelError": True, "domain": "command", "invalidArgument": True,
                        "message": message, "writeErrors": {}, "writeConcernErrors": {}, "errorReply": {}})
    expect = Contains({"success": False, "events": [], "exception": failure}, ("result",))
    return Call(("client.bulk_refusal",), "bulkWrite", {"api": API, **args}, expect)


def histories(vectors):
    for vector in vectors:
        require(set(vector) == {"testIndex", "documents", "arguments"}, "bulk input fields")
        c = Client("bulk_failure_" + str(vector["testIndex"]))
        c.insert(vector["documents"], many=True)
        namespace = "contract." + c.collection
        args = deepcopy(vector["arguments"])
        for model in args["models"]:
            [params] = model.values()
            require("namespace" not in params, "only the rebound collection")
            params["namespace"] = namespace
        if not args["models"] or args.get("writeConcern") == {"w": 0}:
            call = local(args)
        else:
            call, after = bulk_client.execute({namespace: c.data}, args)
            require(not call.expect.fields["success"], "published write failure")
            call = replace(call, rules=(*call.rules, "client.bulk_partial"))
            c.data = after[namespace]
        c.calls.append(call)
        c.find({}, sort={"_id": 1})
        yield c.finish()


def wire():
    for ordered in (True, False):
        b = bulk.Bulk("bulk_unbound_" + str(ordered), ("rows",))
        b.issue([{"insert": 0, "document": {"_id": i}} for i in range(1, 4)])
        filters = [{"_id": 1}, {"$expr": {"$eq": ["$_id", "$$id2"]}}, {"_id": 3}]
        b.issue([{"delete": 0, "filter": f, "multi": False} for f in filters], ordered=ordered, errors_only=False)
        yield b.finish()


@dataclass(frozen=True)
class Case:
    mode: str

    @property
    def name(self):
        return "bulk_peer_" + self.mode

    @property
    def rules(self):
        key = "concern" if self.mode == "concern" else "command"
        return ("client.bulk_peer_sequences", "client.bulk_peer_" + key)

    def hello(self):
        return estimated.Case(False).hello()

    def compile(self):
        require(self.mode in ("command", "concern", "response"), "bulk peer case")
        ns = "contract." + self.name
        doc = {"x": 1} if self.mode == "command" else {"_id": 10 if self.mode == "concern" else 1}
        args = {"models": [{"insertOne": {"namespace": ns, "document": doc}}]}
        if self.mode != "response":
            args["verboseResults"] = True
        event_doc = doc if "_id" in doc else {"_id": Bind("generated", Kind.OBJECT_ID), **doc}
        cmd = {"bulkWrite": 1, "ordered": True, "errorsOnly": not args.get("verboseResults", False),
               "ops": [{"insert": 0, "document": event_doc}], "nsInfo": [{"ns": ns}]}
        event = {"database": "admin", "name": "bulkWrite", "command": Contains(cmd, ("lsid", "txnNumber"))}
        exc = {"writeErrors": {}, "writeConcernErrors": {}, "topLevelError": self.mode != "concern"}
        result = {"events": [event], "success": False, "exception": exc}
        absent = []
        if self.mode == "concern":
            counts = dict.fromkeys(bulk.COUNTS, 0)
            counts["nInserted"] = 1
            item = {"ok": 1.0, "idx": 0, "n": 1}
            cursor = {"id": Long(0), "ns": "admin.$cmd.bulkWrite", "firstBatch": [item]}
            reply = {"ok": 1.0, **counts, "cursor": cursor, "writeConcernError": CONCERN}
            exc["writeConcernErrors"]["0"] = {"code": CONCERN["code"], "message": CONCERN["errmsg"], "details": {}}
            result["result"] = {key + "Count": Long(counts["n" + key.title()])
                                for key in ("inserted", "upserted", "matched", "modified", "deleted")}
            result["result"].update(insertResults={"0": {"insertedId": doc["_id"]}}, updateResults={}, deleteResults={})
        else:
            reply = {"ok": 0.0, "code": 8, "errmsg": "contract command failure"}
            exc.update(code=8, message=Kind.NONEMPTY, domain="server", invalidArgument=False, errorReply=deepcopy(reply))
            absent.append("result")
        call = Call(self.rules, "bulkWrite", {"api": API, **args}, Contains(result, tuple(absent)))
        return ClientHistory(self.name, (call,), retry_writes=self.mode == "response"), (reply,)


CASES = (Case("command"), Case("concern"), Case("response"))
