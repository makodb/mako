"""A private listener closes every matching greeting before a server is known."""

from dataclasses import dataclass, replace

from . import client_batches, collection_bulk, command_logs as log, selection_logs as selection
from .client import Call
from .terms import Bind, Contains, Elements, Kind, Long, Ref, require


APIS = (selection.POOL + "new_with_error", selection.POOL + "set_error_api",
        selection.POOL + "set_apm_callbacks", selection.POOL + "set_structured_log_opts",
        selection.POOL + "pop", selection.POOL + "push", selection.POOL + "destroy",
        "mongoc_collection_insert_one", collection_bulk.CREATE, collection_bulk.PREFIX + "insert_with_opts",
        collection_bulk.PREFIX + "execute", collection_bulk.PREFIX + "destroy", "mongoc_bulkwrite_execute",
        log.COMPONENT, log.LEVEL, log.DATA, log.ENTRY + "get_component",
        log.ENTRY + "get_level", log.ENTRY + "get_message_string")
UNREACHABLE = "client.selection_unreachable"
BULK = "client.selection_bulk_timeout"


@dataclass(frozen=True)
class Case:
    suite: str
    index: int
    method: str

    @property
    def name(self):
        return "selection_unreachable_" + self.suite + "_" + str(self.index)

    @property
    def rules(self):
        return (UNREACHABLE,) if self.method == "insertOne" else (BULK,)

    def hello(self):
        # No greeting reply exists. The peer closes each accepted connection.
        return None

    def greeting(self):
        application = {"name": selection.APPLICATION}
        return Contains({**client_batches.GREETING.fields, "client": Contains({"application": application})})

    def arguments(self):
        insert = {"document": {"x": 1}}
        if self.method == "insertOne":
            return insert
        if self.method == "bulkWrite":
            return {"requests": [{"insertOne": insert}]}
        return {"models": [{"insertOne": {"namespace": "logging-tests.server-selection", **insert}}]}

    def compile(self):
        require(self in CASES, "published unreachable server")
        profile = selection.PROFILES[self.suite]
        observed = {"topologies": Elements({"type": Kind.NONEMPTY}),
                    "descriptions": Elements({"type": Kind.NONEMPTY}, minimum=1, some={"type": "Unknown"})}
        wait = selection.local("pop", self.rules[0], observed, waitFor="unknown", count=1)
        name = "bulkWrite" if self.method == "clientBulkWrite" else "insert"
        logs = [selection.entry(message, name, Bind("operation", Kind.INT64) if message == selection.BEGIN
                                else Ref("operation", Kind.INT64))
                for message in (selection.BEGIN, selection.WAIT, selection.FAIL)]
        common = {"events": [], "logs": logs}
        error = {"selectionFailure": True, "message": Kind.NONEMPTY}
        collection = "server-selection"
        args = self.arguments()
        calls = [*selection.open_pool(), wait]
        if self.method == "bulkWrite":
            calls.extend(selection.bulk_setup(collection, args["requests"][0]["insertOne"]["document"]))
            request = {"api": collection_bulk.PREFIX + "execute"}
            result = Contains({**common, "server": Long(0), **error})
        elif self.method == "clientBulkWrite":
            request = {"api": "mongoc_bulkwrite_execute", **args}
            exc = Contains({"topLevelError": True, "writeErrors": {}, "writeConcernErrors": {}, **error})
            result = Contains({**common, "success": False, "exception": exc}, ("result",))
        else:
            request = {"api": "mongoc_collection_insert_one", "collection": collection, **args}
            result = Contains({**common, "success": False, "error": Contains(error)})
        calls.append(Call(self.rules, None, {**request, "selectionCheck": True}, result))
        if self.method == "bulkWrite":
            calls.append(selection.bulk_cleanup())
        calls.extend(selection.close_pool())
        steps = tuple(replace(step, rules=self.rules) for step in calls)
        return selection.Selection(self.name, steps, profile), ()


CASES = (Case("standalone", 1, "insertOne"), Case("sharded", 1, "insertOne"),
         Case("operation-id", 1, "bulkWrite"), Case("operation-id", 3, "clientBulkWrite"))
