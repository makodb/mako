"""Snapshot reads on one client with up to two live explicit sessions."""

from copy import deepcopy
from dataclasses import replace

from . import query
from .atomic_client import AtomicClient
from .client import PublishedCall
from .session_client import SessionClient
from .terms import Bag, Bind, Contains, Kind, Ref, TextIncludes, ok, require


SUITE = "sessions/unified/snapshot-sessions"
EXAMPLE = "client.snapshot_example"
ORDERED_SITES = {1: (2, 4, 6), 8: (0, 4, 5, 6), 9: (6,)}
READS = ("find", "aggregate", "countDocuments", "distinct")
WRITES = ("insertOne", "updateOne", "findOneAndUpdate")
MAJORITY = {"w": "majority"}
MESSAGE = "Transactions are not supported in snapshot sessions"


class Program(SessionClient):
    """Move the active handle without moving the view between sessions."""

    def __init__(self, index):
        super().__init__(f"snapshot_program_{index}")
        self.handles = {}
        self.times = {}
        self.views = {}
        self.saved = None
        self.operations = []

    def other(self, start):
        for i in range(start, len(self.calls)):
            step = self.calls[i]
            self.calls[i] = replace(step, request={**step.request, "alternateSession": True})

    def open(self, name):
        require(name in ("session0", "session1", "session2") and name not in self.handles
                and len(self.handles) < 2, "two independent snapshot slots")
        self.active = None
        start = len(self.calls)
        self.start(snapshot=True)
        self.handles[name] = self.active
        if name == "session2":
            require(self.saved is not None, "snapshotTime must identify a previous timestamp")
            self.times[name] = self.saved
            self.views[name] = deepcopy(self.views["session0"])
            step = self.calls[start]
            self.calls[start] = replace(step, request={**step.request, "reuseSnapshotTime": True},
                                        rules=(*step.rules, "client.snapshot_copy"))
            self.get_time(name)
        elif name == "session1":
            # Both sessions open before the first operation. No intervening
            # implicit handle can have returned to the pool.
            step = self.calls[-1]
            fields = {**step.expect.fields, "lsid": {"id": Bind(self.active.name, Kind.UUID4, fresh=True)}}
            self.calls[-1] = replace(step, expect=replace(step.expect, fields=fields))
        if name != "session0":
            self.other(start)
        self.active = None

    def get_time(self, name, *, save=False):
        require(name in self.times and name in self.handles, "pinned session required")
        self.method("session_get_snapshot_time", "client.snapshot_time", time=self.times[name])
        if save:
            require(name == "session0" and self.saved is None, "one saved snapshot")
            self.saved = self.times[name]
            step = self.calls.pop()
            self.calls.append(replace(step, rules=(*step.rules, "client.snapshot_copy"),
                                      request={**step.request, "saveSnapshotTime": True}))

    def read(self, name, action, args):
        require(name is None or name in self.handles, "unknown snapshot session")
        self.active = self.handles.get(name)
        current = self.data
        first = name is not None and name not in self.times
        if first:
            self.views[name] = deepcopy(current)
        if name:
            self.data = self.views[name]
        try:
            if action == "find":
                require(set(args) == {"filter"}, "published snapshot filter")
                if args["filter"]:
                    self.find(args["filter"])
                else:
                    self.call("find_with_opts", {"filter": {}, "opts": {}}, ("client.find",),
                              [{"find": self.collection, "filter": {}}], rows=Bag(list(self.data.values())))
            elif action == "aggregate":
                require(set(args) == {"pipeline"}, "published snapshot pipeline")
                self.aggregate(args["pipeline"])
            elif action == "countDocuments":
                require(set(args) == {"filter"}, "published count")
                self.count(args["filter"])
            else:
                require(action == "distinct" and args == {"fieldName": "x", "filter": {}}, "distinct x")
                values = query.distinct(self.data.values(), "x", None, set())
                command = {"distinct": self.collection, "key": "x", "query": {}}
                self.call("read_command_with_opts", {"command": command}, ("client.snapshot_distinct",),
                          [command], reply=ok(values=Bag(values)))
        finally:
            self.data, self.active = current, None
        step = self.calls.pop()
        event, = step.expect.fields["events"]
        cmd = event["command"]
        extra = {}
        request = step.request
        if name:
            concern = {"level": "snapshot"}
            if first:
                self.times[name] = Ref("pinned_" + name)
                path = "atClusterTime" if action == "distinct" else "cursor.atClusterTime"
                extra["snapshotReplies"] = [{"path": path, "time": Bind(self.times[name].name, Kind.LOGICAL_TIME)}]
                request = {**request, "observeSnapshot": True}
            else:
                concern["atClusterTime"] = self.times[name]
            cmd = replace(cmd, fields={**cmd.fields, "readConcern": concern})
        else:
            cmd = replace(cmd, absent=(*cmd.absent, "readConcern"))
        fields = {**step.expect.fields, **extra, "events": [{**event, "command": cmd}]}
        self.calls.append(replace(step, request=request, expect=replace(step.expect, fields=fields),
                                  rules=(*step.rules, "client.snapshot_program")))
        if name:
            self.get_time(name)

    def write(self, action, args):
        require(self.active is None, "outside snapshot session")
        if action == "seed":
            self.insert(args, many=True)
        elif action == "insertOne":
            require(set(args) == {"document"}, "insert snapshot witness")
            self.insert([args["document"]])
        elif action == "updateOne":
            require(set(args) == {"filter", "update"}, "update snapshot witness")
            self.update(args["filter"], args["update"])
        else:
            require(action == "findOneAndUpdate", "known snapshot write")
            AtomicClient.modify(self, action, args)
        step = self.calls.pop()
        event, = step.expect.fields["events"]
        cmd = event["command"]
        cmd = replace(cmd, fields={**cmd.fields, "writeConcern": Contains(MAJORITY)},
                      absent=(*cmd.absent, "readConcern"))
        fields = {**step.expect.fields, "events": [{**event, "command": cmd}], "acknowledged": True}
        self.calls.append(replace(step, request={**step.request, "collectionWriteConcern": MAJORITY},
                                  expect=replace(step.expect, fields=fields),
                                  rules=(*step.rules, "client.snapshot_write")))

    def apply(self, item):
        require(set(item) == {"name", "arguments"}, "source inputs only")
        action, args = item["name"], deepcopy(item["arguments"])
        start = len(self.calls)
        if action in READS:
            name = args.pop("session", None)
            self.read(name, action, args)
            if name and name != "session0":
                self.other(start)
        elif action in WRITES:
            self.write(action, args)
        elif action == "createEntities":
            require(args == {"entities": [{"session": {"id": "session2", "client": "client0", "sessionOptions":
                     {"snapshot": True, "snapshotTime": "savedSnapshotTime"}}}]}, "snapshot time reference")
            self.open("session2")
        elif action == "getSnapshotTime":
            require(not args, "getter has no arguments")
            self.get_time("session0", save=True)
        else:
            require(action == "startTransaction" and not args, "known snapshot operation")
            self.method("session_start_transaction", "client.snapshot_txn", success=False,
                        error=Contains({"invalidState": True, "message": TextIncludes((MESSAGE,))}))
        self.operations.append(start)

    def close(self):
        for name in reversed(self.handles):
            self.active = self.handles[name]
            self.end()
            if name != "session0":
                self.other(len(self.calls) - 1)
        self.handles.clear()


def compile_program(item):
    require(set(item) == {"testIndex", "documents", "steps"} and type(item["testIndex"]) is int
            and 0 <= item["testIndex"] < 13 and item["steps"], "published snapshot inputs")
    c = Program(item["testIndex"])
    c.open("session0")
    if any(step["arguments"].get("session") == "session1" for step in item["steps"]):
        c.open("session1")
    c.write("seed", item["documents"])
    for operation in item["steps"]:
        c.apply(operation)
    c.close()
    c.find({}, sort={"_id": 1})
    for position in ORDERED_SITES.get(item["testIndex"], ()):
        index = c.operations[position]
        step = c.calls[index]
        require(step.command in ("distinct", "find"), "published array result")
        fields = step.expect.fields
        value = fields["rows"] if step.command == "find" else fields["reply"].fields["values"]
        require(type(value) is Bag and len(value.members) > 1, "multi-element published result")
        # Enumerate the view in input order, retaining the first occurrence
        # of each distinct value. Check this sequence alongside the multiset.
        ordered = list(value.members)
        exact = {"rows": ordered} if step.command == "find" else {"reply": Contains({"values": ordered})}
        path = f"/tests/{item['testIndex']}/operations/{position}/expectResult"
        c.calls[index] = PublishedCall.alongside(step, SUITE, path, EXAMPLE, **exact)
    return c.finish(), c.operations
