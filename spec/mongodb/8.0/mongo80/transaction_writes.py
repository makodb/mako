"""First-statement client bulks and shared retryable-write numbering."""

from copy import deepcopy
from dataclasses import dataclass, replace

from . import bulk_client
from .client import Call, Client, ClientHistory
from .commit_programs import Commits, replace_event
from .terms import Bind, Contains, IfPresent, Kind, Long, Ref, TextIncludes, require
from .transaction_client import State


PREFIX = "transactions/unified/"
BULK = "client-bulkWrite"
MIXED = "retryable-writes"
ERROR = "Cannot set write concern after starting a transaction"
LIMIT = {"w": 1}


@dataclass(frozen=True)
class WriteHistory(ClientHistory):
    majority: bool = False


class Writes(Commits):
    def __init__(self, vector):
        super().__init__(vector["testIndex"], True, prefix="writes_" + vector["suite"])
        self.majority = vector["majority"]
        self.source = vector["namespace"]
        if docs := vector["documents"]:
            seed = Client(self.name)
            seed.insert(docs, many=True)
            self.calls.extend(seed.calls)
            self.data = seed.data

    def bulk(self, args):
        require(self.state is State.STARTING and set(args) <= {"models", "verboseResults", "writeConcern"},
                "client bulk is the first statement")
        target = "contract." + self.collection
        for model in args["models"]:
            item, = model.values()
            require(item["namespace"] == self.source, "one published namespace")
            item["namespace"] = target
        if "writeConcern" in args:
            require(args["writeConcern"] == LIMIT and len(args["models"]) == 1
                    and set(args["models"][0]) == {"insertOne"}, "local bulk concern conflict")
            request = {"api": "mongoc_bulkwrite_execute", "useSession": True, **args}
            exception = Contains({"topLevelError": True, "domain": "command", "invalidArgument": True,
                                  "message": TextIncludes((ERROR,))})
            expected = Contains({"events": [], "success": False, "exception": exception}, ("result",))
            self.calls.append(Call(("client.txn_bulk_concern",), "bulkWrite", request, expected))
            return
        step, state = bulk_client.execute({target: self.data}, args)
        require(step.expect.fields["success"], "successful published bulk")
        event, = step.expect.fields["events"]
        command = event["command"]
        fields = {**command.fields, **self._fields(), "startTransaction": True}
        pattern = Contains(fields, (*command.absent, "readConcern", "writeConcern"))
        step = replace(step, request={**step.request, "useSession": True})
        self.calls.append(replace_event(step, pattern, "client.txn_bulk_first"))
        self.data = state[target]
        self.state = State.IN_PROGRESS
        self.empty = False

    def retryable(self, documents, many):
        require(self.state in (State.COMMITTED, State.ABORTED) and self.clock is not None,
                "ordinary insert follows a completed transaction")
        self.insert(documents, many=many)
        self.number += 1
        step = self.calls.pop()
        event, = step.expect.fields["events"]
        cmd = event["command"]
        fields = {**cmd.fields, "ordered": True, "txnNumber": Long(self.number),
                  "readConcern": {"afterClusterTime": self.clock}}
        omit = [key for key in cmd.absent if key != "txnNumber"]
        rule = tuple(key for key in step.rules if key != "client.explicit")
        if many:
            reply = step.expect.fields["reply"]
            ids = {str(i): doc["_id"] for i, doc in enumerate(documents)}
            value = replace(reply, fields={**reply.fields, "insertedIds": IfPresent(ids)})
            expect = replace(step.expect, fields={**step.expect.fields, "reply": value})
            step = replace(step, expect=expect)
        pattern = Contains(fields, (*omit, "startTransaction", "autocommit", "writeConcern"))
        self.calls.append(replace_event(replace(step, rules=rule), pattern, "client.retry_id",
                                        "client.txn_shared_number"))

    def issue(self, step):
        require(set(step) == {"name", "arguments"}, "transaction write inputs")
        action, args = step["name"], deepcopy(step["arguments"])
        if action == "startTransaction":
            require(args in ({}, {"writeConcern": LIMIT}), "default or one acknowledgement")
            self.begin(w=args.get("writeConcern", {}).get("w"))
        elif action == "clientBulkWrite":
            self.bulk(args)
        elif action in ("commitTransaction", "abortTransaction"):
            require(not args, "no terminal arguments")
            if self.options.get("w") == 1:
                self.complete(action == "commitTransaction")
            else:
                self.terminal(action == "commitTransaction")
        elif action == "insertOne" and self.state is State.STARTING:
            require(set(args) == {"document"}, "transaction insert")
            self.statement(args["document"])
        elif action == "insertOne":
            require(set(args) == {"document"}, "ordinary insert")
            self.retryable([args["document"]], False)
        else:
            require(action == "insertMany" and set(args) == {"documents"}, "ordinary insert batch")
            self.retryable(args["documents"], True)
        op = self.calls[-1]
        self.offsets.append(len(self.calls) - 1)
        self.calls[-1] = replace(op, rules=(*op.rules, "client.txn_write_program"))
        self.inspect()
        if op.command in ("commitTransaction", "abortTransaction") or (
                op.command == "insert" and self.state is State.NONE):
            self.clock = Ref("completed" + str(len(self.offsets)))
            self.method("session_get_operation_time", "client.operation_time",
                        operationTime=Bind(self.clock.name, Kind.LOGICAL_TIME))


def compile_program(vector):
    require(set(vector) == {"suite", "testIndex", "namespace", "majority", "documents", "steps"}
            and vector["suite"] in (BULK, MIXED) and type(vector["testIndex"]) is int
            and 0 <= vector["testIndex"] < (3 if vector["suite"] == BULK else 1)
            and type(vector["majority"]) is bool, "published transaction writes")
    c = Writes(vector)
    for item in vector["steps"]:
        c.issue(item)
    if c.state is State.STARTING:
        require("client.txn_bulk_concern" in c.calls[c.offsets[-1]].rules, "cleanup after local rejection")
        c.complete(False)
    c.end()
    c.find({}, sort={"_id": 1})
    plan = c.finish()
    return WriteHistory(plan.name, plan.steps, plan.profile, retry_writes=True, majority=c.majority), c.offsets
