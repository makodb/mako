"""Single-statement writes as observed by libmongoc, including per-item errors."""

from copy import deepcopy
from dataclasses import replace

from . import apm, stable_client, writes
from .client import Client
from .crud_programs import seed
from .terms import Bind, Contains, IfPresent, Kind, Long, Number, OneOf, Ref, SameInteger, ok, require


METHODS = ("insertOne", "insertMany", "updateOne", "updateMany", "deleteOne", "deleteMany")
RULE = "client.apm_write"
ERROR = "client.apm_write_error"
READ = "client.apm_write_state"
CHOICE = "writeVictim"


def outcomes(data, command, many):
    """Choose one matching key only inside the state transition, never on the wire."""
    name = next(iter(command))
    item, = command[name + "s"]
    rows = writes.choose(data, item["q"], None, True, set())
    alternatives = [item["q"]] if many or len(rows) <= 1 else [{"_id": row["_id"]} for row in rows]
    change = writes.update if name == "update" else writes.delete
    replies, states = [], []
    for predicate in alternatives:
        state = deepcopy(data)
        operation = {**item, "q": predicate}
        request = {name: command[name], name + "s": [operation]}
        replies.append(change(state, request, set()))
        states.append(state)
    require(all(r == replies[0] for r in replies), "single-write alternatives must agree on counts")
    return replies[0], states


def change(c, name, args):
    many = name.endswith("Many")
    update = name.startswith("update")
    cmd = "update" if update else "delete"
    api = cmd + ("_many" if many else "_one")
    selector = args["filter"]
    public = {"filter": selector}
    item = {"q": selector}
    if update:
        require(set(args) in ({"filter", "update"}, {"filter", "update", "upsert"})
                and args.get("upsert", True) is True, "published update options")
        public["update"] = item["u"] = args["update"]
        if many:
            item["multi"] = True
        if "upsert" in args:
            public["opts"] = {"upsert": True}
            item["upsert"] = True
        malformed = item["u"] == {"$unsupported": {"x": 1}}
    else:
        require(set(args) == {"filter"}, "published delete options")
        item["limit"] = 0 if many else 1
        malformed = selector == {"_id": {"$unsupported": 1}}
    wire = {cmd: c.collection, cmd + "s": [item], "ordered": True}
    if malformed:
        require("upsert" not in item and (not update or selector == {"_id": {"$gt": 1}}),
                "one rejected operation")
        code = Bind("writeCode", Kind.POSITIVE)
        same = SameInteger(Ref(code.name, code.kind))
        issue = {"index": Number(0, True), "code": code, "errmsg": Kind.NONEMPTY}
        reply = Contains({"ok": Number(1), "n": Number(0, True), "writeErrors": [Contains(issue)]},
                         ("writeConcernError", "upserted"))
        fields = {"writeErrors": [Contains({**issue, "code": same})]}
        error = Contains({"domain": "server", "code": same, "message": Kind.NONEMPTY})
        states = [c.data]
    else:
        reply, states = outcomes(c.data, wire, many)
        fields = {}
    n = reply.fields["n"].value
    if update:
        inserted = reply.fields.get("upserted", [])
        fields.update(matchedCount=n - len(inserted), upsertedCount=len(inserted),
                      modifiedCount=0 if malformed else reply.fields["nModified"].value)
        if inserted:
            entry, = inserted
            fields["upsertedId"] = entry.fields["_id"]
            reply = replace(reply, fields={**reply.fields, "upserted": [entry.fields]})
        # The defaults may be omitted, but an unrelated nested key is not allowed.
        wire["updates"] = [{"multi": IfPresent(False), "upsert": IfPresent(False), **item}]
    else:
        fields["deletedCount"] = n
    result = Contains(fields, () if "upsertedId" in fields else ("upsertedId",))
    c.call(api, public, ("client." + cmd,), [wire], reply=result, success=not malformed,
           **({"error": error} if malformed else {}))
    return reply, states


def insert(c, name, args):
    many = name == "insertMany"
    require(set(args) == ({"documents"} if many else {"document"}), "published insert arguments")
    documents = args["documents"] if many else [args["document"]]
    require(len(documents) == 1 and "_id" in documents[0], "one explicit key")
    c.insert(documents, many=many)
    call = c.calls.pop()
    event, = call.expect.fields["events"]
    command = event["command"]
    sent = replace(command, fields={**command.fields, "ordered": True})
    fields = {**call.expect.fields, "events": [{**event, "command": sent}]}
    c.calls.append(replace(call, expect=replace(call.expect, fields=fields)))
    public = fields["reply"].fields
    n = Number(public["insertedCount"], True)
    if fields["success"]:
        return ok(n=n), [c.data]
    return Contains({"ok": Number(1), "n": n, "writeErrors": public["writeErrors"]},
                    ("writeConcernError",)), [c.data]


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "arguments"}
            and vector["suite"] in METHODS and type(vector["testIndex"]) is int
            and vector["testIndex"] >= 0 and vector["documents"], "monitored write inputs only")
    name = vector["suite"]
    c = Client("observed_" + name + "_" + str(vector["testIndex"]))
    seed(c, vector["documents"])
    c.calls[0] = stable_client.annotate(c.calls[0], None)
    c.calls.extend(apm.start())
    apply = insert if name.startswith("insert") else change
    reply, states = apply(c, name, vector["arguments"])
    call = stable_client.annotate(c.calls.pop(), None)
    rules = (RULE,) if call.expect.fields["success"] else (RULE, ERROR)
    c.calls.append(apm.observe(call, 1, reply, rules=rules))

    # The published event window ends before this independent read.
    c.data = states[0]
    c.find({}, sort={"_id": 1})
    read = stable_client.annotate(c.calls.pop(), None)
    choices = tuple([state[key] for key in sorted(state)] for state in states)
    rows = choices[0] if len(choices) == 1 else OneOf(choices, agreement=CHOICE)
    read = replace(read, expect=replace(read.expect, fields={**read.expect.fields, "rows": rows}))
    cursor = Contains({"ns": "contract." + c.collection, "id": Long(0), "firstBatch": rows})
    c.calls.append(apm.observe(read, 2, ok(cursor=cursor), rules=(READ,)))
    return c.finish()
