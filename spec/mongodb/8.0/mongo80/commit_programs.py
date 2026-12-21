"""Published commit sequences on one causally consistent C session."""

from dataclasses import replace

from .client import Client
from .terms import Bind, Contains, Kind, Number, Ref, TextIncludes, ok, require
from .transaction_client import State, TransactionClient


SUITE = "transactions/unified/commit"
STEPS = ("startTransaction", "insertOne", "commitTransaction", "abortTransaction")
NONE = "No transaction started"
ABORTED = "Cannot call commitTransaction after calling abortTransaction"
LABELS = ("TransientTransactionError", "UnknownTransactionCommitResult")


def replace_event(step, command, *rules):
    event, = step.expect.fields["events"]
    fields = {**step.expect.fields, "events": [{**event, "command": command}]}
    return replace(step, expect=replace(step.expect, fields=fields), rules=(*step.rules, *rules))


class Commits(TransactionClient):
    def __init__(self, index, retry_writes, *, prefix="commit_program"):
        super().__init__(prefix + "_" + str(index), start=False)
        self.retry_writes = retry_writes
        self.offsets = []
        self.clock = None
        create = {"create": self.collection}
        Client.call(self, "write_command_with_opts", {"command": create}, ("client.write_command",),
                    [create], reply=ok())
        self.start()

    def invalid(self, action, args=None):
        require(self.state is State.NONE or (action == "commit" and self.state is State.ABORTED),
                "published terminal state rejection")
        message = NONE if self.state is State.NONE else ABORTED
        error = Contains({"invalidState": True, "message": TextIncludes((message,))})
        self.method("session_" + action + "_transaction", "client.txn_invalid", args, success=False, error=error)

    def start_txn(self, args):
        require(args in ({}, {"writeConcern": {"w": 10}}), "one-voter acknowledgement settings")
        self.begin(w=None)
        if args:
            self.options["w"] = args["writeConcern"]["w"]
            step = self.calls.pop()
            self.calls.append(replace(step, request={**step.request, **self.options}))

    def statement(self, document):
        first = self.state is State.STARTING
        outside = self.state in (State.COMMITTED, State.ABORTED)
        require(first or (outside and not self.retry_writes), "first statement or ordinary session write")
        self.insert([document])
        step = self.calls.pop()
        started, = step.expect.fields["events"]
        base = started["command"]
        fields = {**base.fields, "ordered": True}
        absent = set(base.absent)
        if outside:
            absent.update(("autocommit", "startTransaction"))
        if self.clock:
            absent.discard("readConcern")
            fields["readConcern"] = {"afterClusterTime": self.clock}
        else:
            absent.add("readConcern")
        self.calls.append(replace_event(step, Contains(fields, tuple(sorted(absent))), "client.commit_causal"))

    def terminal(self, commit):
        repeated = self.state is State.COMMITTED
        self.complete(commit)
        step = self.calls.pop()
        if not step.command or repeated:
            self.calls.append(step)
            return
        event, = step.expect.fields["events"]
        base = event["command"]
        if "w" not in self.options:
            fields = dict(base.fields)
            del fields["writeConcern"]
            step = replace_event(step, Contains(fields, (*base.absent, "writeConcern")))
        else:
            require(commit and self.options == {"w": 10}, "unsatisfiable commit only")
            # The commit takes effect even if ten acknowledgements are impossible.
            error = Contains({"code": Number(100, True), "errmsg": Kind.NONEMPTY})
            reply = Contains({"ok": Number(1), "writeConcernError": error})
            fields = {**step.expect.fields, "success": False, "reply": reply,
                      "error": Contains({"invalidState": False, "message": Kind.NONEMPTY}),
                      "commitLabels": dict.fromkeys(LABELS, False)}
            step = replace(step, request={**step.request, "inspectCommitLabels": True}, expect=Contains(fields),
                           rules=(*step.rules, "client.commit_unsatisfied"))
        self.calls.append(step)

    def issue(self, step):
        require(set(step) == {"name", "arguments"} and step["name"] in STEPS, "commit operation inputs")
        name, args = step["name"], step["arguments"]
        if name == "startTransaction":
            self.start_txn(args)
        elif name == "insertOne":
            require(set(args) == {"document"}, "one insert with bound session")
            self.statement(args["document"])
        else:
            require(not args, "commit and abort have no arguments")
            self.terminal(name == "commitTransaction")
        operation = self.calls[-1]
        self.offsets.append(len(self.calls) - 1)
        self.calls[-1] = replace(operation, rules=(*operation.rules, "client.commit_program"))
        self.inspect()
        if operation.command in ("commitTransaction", "abortTransaction") and operation.expect.fields["success"]:
            self.clock = Ref("completed" + str(len(self.offsets)))
            self.method("session_get_operation_time", "client.operation_time",
                        operationTime=Bind(self.clock.name, Kind.LOGICAL_TIME))


def compile_program(vector):
    require(set(vector) == {"testIndex", "steps", "retryWrites"} and type(vector["testIndex"]) is int
            and 0 <= vector["testIndex"] < 10 and vector["steps"] and type(vector["retryWrites"]) is bool,
            "published commit program")
    c = Commits(vector["testIndex"], vector["retryWrites"])
    for item in vector["steps"]:
        c.issue(item)
    c.end()
    c.find({}, sort={"_id": 1})
    return replace(c.finish(), retry_writes=c.retry_writes), c.offsets
