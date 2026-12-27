"""Unacknowledged hinted writes. Check dispatch and keep state claims separate."""

from dataclasses import dataclass

from . import collection_bulk, estimated
from .client import Call, Client, ClientHistory, ComparedCall, event
from .terms import Contains, IfPresent, Kind, Long, require


SUFFIX = "-hint-unacknowledged"
ORDINARY = ("updateOne", "updateMany", "replaceOne", "deleteOne", "deleteMany")
ATOMIC = ("findOneAndDelete", "findOneAndReplace", "findOneAndUpdate")
METHODS = (*ORDINARY, *ATOMIC, *("bulkWrite-" + m for m in ORDINARY))
CONCERN = {"w": 0}
EXECUTE = collection_bulk.PREFIX + "execute"
MODIFY = "mongoc_collection_find_and_modify_with_opts"
REFUSAL = "client.unack_delete_refusal"


def api(method):
    if method.startswith("bulkWrite-"):
        return EXECUTE
    if method in ATOMIC:
        return MODIFY
    return "mongoc_collection_" + method.removesuffix("Many").removesuffix("One") + (
        "_many" if method.endswith("Many") else "_one")


APIS = tuple(dict.fromkeys(api(method) for method in METHODS))


@dataclass(frozen=True)
class Case:
    method: str
    document: bool

    @property
    def name(self):
        return "silent_hint_" + self.method + ("_key" if self.document else "_name")

    @property
    def rules(self):
        return ("client.hint_socket",)

    def hello(self):
        return estimated.Case(False).hello()

    def arguments(self):
        require(self.method in METHODS and type(self.document) is bool, "published hint form")
        name = self.method.removeprefix("bulkWrite-")
        args = {"filter": {"_id": {"$gt": 1}}}
        if name in ("replaceOne", "findOneAndReplace"):
            args["replacement"] = {"x": 111}
        elif name not in ("deleteOne", "deleteMany", "findOneAndDelete"):
            args["update"] = {"$inc": {"x": 1}}
        args["hint"] = {"_id": 1} if self.document else "_id_"
        return {"requests": [{name: args}]} if name != self.method else args

    def steps(self, target, *, peer):
        name = self.method.removeprefix("bulkWrite-")
        bulk = name != self.method
        arguments = self.arguments()
        args = arguments["requests"][0][name] if bulk else arguments
        selector, hint = args["filter"], args["hint"]
        change = args.get("replacement", args.get("update"))
        req = {"api": api(self.method), "collection": target, "collectionWriteConcern": CONCERN,
               "filter": selector, "opts": {"hint": hint}}
        if change is not None:
            req["update"] = change
        if name in ATOMIC:
            cmd = {"findAndModify": target, "query": selector, "hint": hint}
            if change is None:
                req["remove"] = cmd["remove"] = True
            else:
                cmd["update"] = change
        elif name.startswith("delete"):
            stmt = {"q": selector, "hint": hint, "limit": int(name == "deleteOne")}
            cmd = {"delete": target, "deletes": [stmt]}
        else:
            stmt = {"q": selector, "hint": hint, "u": change, "upsert": IfPresent(False),
                    "multi": True if name == "updateMany" else IfPresent(False)}
            cmd = {"update": target, "updates": [Contains(stmt, ("writeConcern",))]}
        cmd["writeConcern"] = CONCERN
        absent = ("lsid", "txnNumber") + (() if name in ATOMIC else ("hint",))
        fields = {"events": [event(cmd, absent)], "reply": {}}
        rules = self.rules if peer else ("client.unack_hint",)
        observed = rules if peer else (*rules, "client.monitor")
        verb = next(iter(cmd))
        if not bulk:
            result = Contains({**fields, "success": True, "acknowledged": False}, ("error",))
            return (Call(observed, verb, req, result),)

        def local(function, expected, **params):
            call = {"api": function, **params}
            return Call(rules, None, call, Contains({"events": [], **expected}, ("error", "message")))

        add = collection_bulk.PREFIX + collection_bulk.ACTIONS[name] + "_with_opts"
        model = {"selector": selector, "opts": {"hint": hint}}
        if change is not None:
            model["document"] = change
        done = Contains({**fields, "server": Kind.POSITIVE}, ("message", "code", "error"))
        execute = Call(observed, verb, {"api": EXECUTE}, done)
        if not peer and self.method == "bulkWrite-deleteMany":
            refusal = Contains({"events": [], "reply": {}, "server": Long(0),
                                "message": Kind.NONEMPTY, "code": Kind.POSITIVE})
            execute = ComparedCall.alongside(execute, REFUSAL, refusal)
        return (local(collection_bulk.CREATE, {"created": True, "acknowledged": False},
                      collection=target, collectionWriteConcern=CONCERN, opts={}),
                local(add, {"queued": True}, **model),
                execute,
                local(collection_bulk.PREFIX + "destroy", {}))

    def compile(self):
        return ClientHistory(self.name, self.steps(self.name, peer=True)), (None,)


CASES = tuple(Case(method, document) for method in METHODS for document in (False, True))


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "arguments"}, "hint inputs only")
    suite = vector["suite"]
    require(suite.endswith(SUFFIX), "published unacknowledged write")
    method = suite.removesuffix(SUFFIX)
    cases = [c for c in CASES if c.method == method and c.arguments() == vector["arguments"]]
    require(len(cases) == 1, "one reviewed hint variant")
    [case] = cases
    c = Client(case.name)
    c.insert(vector["documents"], many=True)
    require(set(c.data) >= {1, 2}, "untouched probe and a matching row")
    c.calls.extend(case.steps(c.collection, peer=False))
    # Unacknowledged dispatch does not guarantee a successful mutation.
    # The next answer must belong to the read on this same connection.
    c.find({"_id": 1})
    return c.finish()
