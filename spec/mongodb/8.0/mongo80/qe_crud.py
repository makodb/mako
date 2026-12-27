"""Range CRUD, storage tags and exact C command submissions."""

from . import qe_explicit as x, qe_range as r, queryable as q
from .terms import Bind, Contains, IfPresent, Kind, Ref, ok, require


ACTIONS = ("InsertFind", "Aggregate", "Update", "FindOneAndUpdate", "Delete")
LENGTHS = {"Date": 8, "Int": 8, "Long": 8, "Double": 64, "Decimal": 128,
           "DoublePrecision": 15, "DecimalPrecision": 15}
WRITE = "client.range_change"
CHECK = "client.range_storage"
PREDICATE = r.Predicate((("$gt", 0),))


def fixture(inputs, domain):
    row, = inputs
    vectors = q.vault.decoded(row["rangeVectors"][domain.name])
    tags = vectors["tags"]
    require(Kind.ENCRYPTED.accepts(vectors["query"]) and len(tags) == 3 and
            all(len(group) == LENGTHS[domain.name] and
                all(Kind.BINARY.accepts(t) and len(t.data) == 32 for t in group) for group in tags),
            "invalid public range vector")
    return tags


def effects(domain, action):
    require(action in ACTIONS, "published range CRUD command")
    found, = PREDICATE.select(domain, (0, 1))
    identifier = found["_id"]
    state = {0: 0, 1: 1}
    result = [found]
    if action == "Delete":
        del state[identifier]
        result = {"deletedCount": 1}
    if action in ("FindOneAndUpdate", "Update"):
        state[identifier] = 2
        result = found if action == "FindOneAndUpdate" else {"matchedCount": 1, "modifiedCount": 1, "upsertedCount": 0}
    return result, state


def command(action, predicate, update=None):
    if action == "Delete":
        return {"delete": q.COLL, "deletes": [{"q": predicate, "limit": 1}], "ordered": True}
    if action == "Update":
        entry = {"q": predicate, "u": update, "multi": False, "upsert": False}
        return {"update": q.COLL, "ordered": True, "updates": [entry], "$db": q.DB}
    if action == "FindOneAndUpdate":
        return {"findAndModify": q.COLL, "query": predicate, "update": update}
    if action == "Aggregate":
        return {"aggregate": q.COLL, "pipeline": [{"$match": predicate}], "cursor": {}}
    require(action == "InsertFind", "unknown range command")
    return {"find": q.COLL, "filter": predicate}


def execute(domain, action, predicate, result):
    if action in ("Aggregate", "InsertFind"):
        return x.read(domain, "aggregate" if action == "Aggregate" else "find", predicate, result, initial=True)
    api = {"Update": "update_one", "Delete": "delete_one",
           "FindOneAndUpdate": "find_and_modify_with_opts"}[action]
    request = {"filter": predicate}
    if action != "Delete":
        request["update"] = {"$set": {domain.path: Ref("updated", Kind.ENCRYPTED)}}
    cmd = command(action, predicate, request.get("update"))
    if action == "Update":
        op, = cmd["updates"]
        cmd["updates"] = [Contains({**op, "multi": IfPresent(False), "upsert": IfPresent(False)})]
    cmd["encryptionInformation"] = q.schema(domain.fields())
    events = [q.event(cmd)]
    if action == "FindOneAndUpdate":
        reply = ok(value=Contains(result))
        events.extend((q.vault_metadata(), q.lookup([q.FIRST])))
    else:
        reply = Contains(result, ("upsertedId",))
    return q.call(WRITE, "mongoc_collection_" + api, database=q.DB, collection=q.COLL,
                  events=events, result={"reply": reply}, **request)


def stored(domain, state, tags):
    rows = [{"_id": i, domain.path: Kind.ENCRYPTED, q.SAFE: tags[n]} for i, n in state.items()]
    order = {"sort": {"_id": 1}}
    return q.call(CHECK, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL, filter={},
                  opts=order, plain=True, events=[q.event({"find": q.COLL, "filter": {}, **order})],
                  result={"rows": rows})


def name(domain, action):
    return "range-crud-" + domain.name.lower() + "-" + action.lower()


def program(domain, action, inputs, *, tags=None):
    key, master, _ = q.fixtures(inputs)
    result, state = effects(domain, action)
    steps = [q.plain(), *q.seed([key]), q.create(domain.fields()), *q.configure(master), *x.configure(master),
             *x.options(domain), *x.write(domain, 0, initial=True), *x.write(domain, 1)]
    if action in ("Update", "FindOneAndUpdate"):
        steps.append(x.explicit("encrypt", x.INSERT, value=domain.value(2),
                                expect={"value": Bind("updated", Kind.ENCRYPTED)}))
    expr = PREDICATE.expression(domain)
    steps.extend([x.explicit("encrypt_opts_set_query_type", queryType="range"),
                  x.explicit("encrypt_expression", x.EXPR, expression=expr,
                             expect={"value": x.payload(expr, domain, "gt", Bind)}),
                  x.explicit("encrypt_opts_destroy"), x.explicit("destroy"),
                  execute(domain, action, x.payload(expr, domain, "gt", Ref), result),
                  stored(domain, state, fixture(inputs, domain) if tags is None else tags)])
    rows = [{"_id": i, domain.path: domain.value(n)} for i, n in state.items()]
    steps.append(x.read(domain, "find", {}, rows, initial=action in ("Delete", "Update"), source=CHECK))
    return q.finish(name(domain, action), steps)


def histories(inputs):
    return [program(d, action, inputs) for d in map(r.WholeValues, r.TYPES) for action in ACTIONS]
