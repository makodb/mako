"""Ordinary C operations on the public encrypted documents, with no provider."""

from dataclasses import replace

from . import classic as c, classic_crud as m, classic_live as local, operator_trials, qe_validator
from . import queryable as q
from .terms import Bag, Contains, IfPresent, Kind, Long, ok, require


STATE = "client.classic_control_state"
RANDOM = "client.classic_control_match"
RENAME = "client.classic_control_rename"
VALIDATOR = "client.classic_control_alias"
ARGUMENT = "client.classic_control_argument"
ADMIN = "client.classic_control_admin"


def admin_operation(case):
    require(q.DB == "default" and case.file == m.AGG, "non-administrative namespace only")
    stages = [{"$currentOp": {"allUsers": False, "idleConnections": False, "localOps": True}},
              {"$match": {"command.aggregate": {"$eq": 1}}}, {"$project": {"command": 1}},
              {"$project": {"command.lsid": 0}}]
    cmd = {"aggregate": 1, "pipeline": stages, "cursor": {}}
    event = q.event(cmd)
    op = q.call(ADMIN, "mongoc_database_command_simple", database=q.DB, command=cmd, events=[event], plain=True)
    return replace(op, expect=operator_trials.server_failure(operator_trials.failure(None), event))


def read(case):
    predicate = case.query()
    if case.file == m.FIND:
        return replace(q.find(predicate, [], plain=True), rules=(RANDOM,))
    if case.file == m.COUNT:
        cmd = {"aggregate": q.COLL, "cursor": {}, "pipeline": [{"$match": predicate},
               {"$group": {"_id": 1, "n": {"$sum": 1}}}]}
        return q.call(RANDOM, "mongoc_collection_count_documents", database=q.DB, collection=q.COLL,
                      filter=predicate, plain=True, events=[q.event(cmd)], result={"count": Long(0)})
    require(case.file == m.DISTINCT, "randomized field read")
    cmd = {"distinct": q.COLL, "query": predicate, "key": m.FIELD}
    return q.call(RANDOM, "mongoc_database_command_simple", database=q.DB, command=cmd, plain=True,
                  events=[q.event(cmd)], result={"reply": ok(values=[])})


def update(case):
    query = {} if case.file == m.ALIAS else case.query()
    change = case.change()
    args = {"database": q.DB, "collection": q.COLL, "filter": query, "update": change, "plain": True}
    if case.file == m.UPDATE and case.index == 5:
        step = q.call(ARGUMENT, "mongoc_collection_update_one", **args)
        error = Contains({"domain": "command", "invalidArgument": True, "message": Kind.NONEMPTY})
        return replace(step, command="update", expect=Contains({"success": False, "events": [], "error": error}))
    if case.file == m.ALIAS:
        item = Contains({"index": 0, "code": 121, "errmsg": Kind.NONEMPTY})
        error = Contains({"domain": "server", "code": 121, "message": Kind.NONEMPTY})
        statement = Contains({"q": query, "u": change, "multi": IfPresent(False), "upsert": True})
        event = q.event({"update": q.COLL, "ordered": True, "updates": [statement]})
        op = q.call(VALIDATOR, "mongoc_collection_update_one", opts={"upsert": True}, events=[event], **args)
        reply = Contains({"matchedCount": 0, "modifiedCount": 0, "upsertedCount": 0,
                          "writeErrors": [item]}, ("upsertedId",))
        return replace(op, expect=Contains({"error": error, "success": False, "events": [event], "reply": reply}))
    multi = case.file == m.MANY
    require(case.random_query or case.file == m.UPDATE and case.index == 4, "unmatched write or rename")
    matches = 0 if case.random_query else 1
    event = q.event(local.update_command(query, change, multi=multi))
    reply = Contains({"matchedCount": matches, "modifiedCount": matches, "upsertedCount": 0}, ("upsertedId",))
    api = "mongoc_collection_update_many" if multi else "mongoc_collection_update_one"
    return q.call(RANDOM if case.random_query else RENAME, api, **args, events=[event], result={"reply": reply})


def program(case, inputs):
    require(not local.supported(case) and case.file != m.COMMAND, "case needs a separate ordinary client control")
    values = inputs[0]["classicAWS"]
    initial = q.vault.decoded(case.raw(values["equal"], values["random"], initial=True))
    steps = [q.plain()]
    steps.append(replace(c.create(qe_validator.schema()), rules=(STATE,)))
    if initial:
        steps.append(replace(local.plain_docs(initial), rules=(STATE,)))
    if case.file == m.AGG:
        action = admin_operation(case)
    elif case.file in (m.FIND, m.DISTINCT, m.COUNT):
        action = read(case)
    else:
        action = update(case)
    after = initial
    if RENAME in action.rules:
        row, = initial
        after = [{"_id": row["_id"], "random": row[m.FIELD]}]
    steps.extend((action, replace(q.find({}, Bag(after), plain=True), rules=(STATE,))))
    return q.finish("control-" + case.label, steps)


def histories(inputs):
    return [program(case, inputs) for case in m.cases() if not local.supported(case) and case.file != m.COMMAND]
