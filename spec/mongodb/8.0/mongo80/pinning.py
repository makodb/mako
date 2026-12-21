"""Published transactions on two routers. No assertion direction is input."""

from dataclasses import replace

from . import pin_faults, replica, routed_txn
from .client import Client
from .commit_programs import Commits, replace_event
from .terms import Bag, Bind, Contains, Kind, Long, Ref, require
from .transaction_client import State


PREFIX = "transactions/unified/"
UNPIN = "mongos-unpin"
NORMAL = (1, 4, 5, 6)
INTERRUPTED = (0, 2, 3)
SAMPLE = "inspectOwner"
RELEASE = "client.router_unpin"
ORDINARY = "client.router_outside"
TOKEN = Ref("lastRecovery", Kind.DOCUMENT)


class Pins(Commits):
    def __init__(self, row):
        super().__init__(row["testIndex"], True, prefix="router_" + row["suite"].replace("-", "_"))
        self.pinned = False
        self.generated = 0
        self.fault = row.get("fault")

    def generated_insert(self, document):
        require(document == {"x": 1} and self.state in (State.STARTING, State.COMMITTED),
                "unpin insert with no supplied id")
        first = self.state is State.STARTING
        self.generated += 1
        ref = Ref("generated" + str(self.generated), Kind.OBJECT_ID)
        sent = {"_id": Bind(ref.name, ref.kind, fresh=True), **document}
        command = {"insert": self.collection, "ordered": True, "documents": [sent]}
        self.call("insert_one", {"document": document}, ("client.oid",), [command],
                  reply=Contains({"insertedCount": 1, "insertedId": ref}))
        self.data[ref.name] = {"_id": ref, **document}
        step = self.calls.pop()
        if first:
            self.pinned = True
            self.calls.append(routed_txn.observe(step, 1, True, token=TOKEN))
        else:
            self.pinned = False
            self.number += 1
            original = step.expect.fields["events"][0]["command"]
            absent = tuple(k for k in original.absent if k != "txnNumber")
            fields = {**original.fields, "txnNumber": Long(self.number)}
            pattern = Contains(fields, (*absent, "autocommit", "startTransaction", "recoveryToken"))
            self.calls.append(replace_event(step, pattern, ORDINARY))

    def issue(self, op):
        name, args = op["name"], op["arguments"]
        require(set(op) == {"name", "arguments"}, "only operation inputs")
        if name == "startTransaction":
            require(not args and self.state in (State.NONE, State.COMMITTED), "new transaction")
            self.begin(w=None)
            self.pinned = False
        elif name == "insertOne":
            require(set(args) == {"document"}, "insertOne document")
            self.generated_insert(args["document"])
        elif name in ("commitTransaction", "abortTransaction"):
            require(not args and self.pinned and self.state is State.IN_PROGRESS, "pinned completion")
            if self.fault:
                routed_txn.owner(self, True)
            self.pinned = name == "commitTransaction"
            self.terminal(self.pinned)
            self.calls[-1] = routed_txn.observe(self.calls[-1], 2, use=TOKEN)
            if self.fault:
                self.calls[-1] = pin_faults.terminal(self.calls[-1], self.fault)
                # The terminal command never reached the participant. Only
                # preceding committed data are visible to an outside reader.
                self.pinned = False
                self.data = self.before
        elif name == "find":
            require(self.state is State.COMMITTED and args == {"filter": {"x": 1}}, "post-commit read")
            self.call("find_with_opts", args, ("client.find", "client.oid", ORDINARY),
                      [{"find": self.collection, **args}], rows=list(self.data.values()),
                      absent=("autocommit", "startTransaction", "recoveryToken"))
            self.pinned = False
        else:
            require(name == SAMPLE and not args, "public session accessor")
            routed_txn.owner(self, self.pinned)
            step = self.calls[-1]
            self.calls[-1] = replace(step, rules=(*step.rules, RELEASE))
        self.offsets.append(len(self.calls) - 1)

    def readback(self):
        if self.state is State.STARTING:
            self.terminal(False)
        self.end()
        reader = Client(self.name)
        reader.call("find_with_opts", {"filter": {}}, ("client.find", "client.oid"),
                    [{"find": self.collection, "filter": {}}], rows=Bag(list(self.data.values())))
        self.calls.extend(reader.calls)
        return replace(self.finish(), profile=replica.ROUTERS, retry_writes=True, retry_reads=True), self.offsets


def compile_program(row):
    require(set(row) - {"fault"} == {"suite", "testIndex", "steps"} and row["suite"] == UNPIN
            and type(row["testIndex"]) is int and row["testIndex"] in (*NORMAL, *INTERRUPTED)
            and ("fault" in row) == (row["testIndex"] in INTERRUPTED), "published unpin program")
    names = [s["name"] for s in row["steps"]]
    require(names[:2] == ["startTransaction", "insertOne"], "transaction and insert")
    if "fault" in row:
        require(type(row["fault"]) is dict and row["fault"] and len(names) == 4
                and names[2] in ("commitTransaction", "abortTransaction") and names[3] == SAMPLE,
                "targeted completion and sample")
    else:
        require(names[2:] == ["abortTransaction", SAMPLE] or len(names) == 6
                and names[2:4] == ["commitTransaction", SAMPLE]
                and names[4] in ("insertOne", "find", "startTransaction") and names[5] == SAMPLE,
                "published completion and samples")
    client = Pins(row)
    for op in row["steps"]:
        client.issue(op)
    return client.readback()
