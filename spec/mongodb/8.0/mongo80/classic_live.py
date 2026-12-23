"""Exercise the classic CRUD semantics with a local provider and private replica."""

from dataclasses import replace

from . import classic as c, classic_crud as m, collection_bulk, qe_equality, qe_validator, queryable as q
from .terms import Bag, Bind, Contains, IfPresent, Kind, Long, Number, Ref, TextIncludes, ok, require


BYPASS = "client.classic_bypass"
SEED = "client.classic_seed"
READ = "client.classic_read"
WRITE = "client.classic_write"
MODIFY = "client.classic_find_modify"
BULK = "client.classic_bulk"
ABSENT = "client.classic_missing"
FINAL = "client.classic_state"
RANDOM = Ref("randomized", Kind.ENCRYPTED)


def supported(case):
    return not case.rejected or case.file == m.MISSING


def label(case):
    return m.Case(m.BYPASS).label if case.file == m.BYPASS else case.label


def configure(master, schema=None):
    for op in q.configure(master, schema_map={q.NAMESPACE: schema} if schema is not None else None):
        if op.request["api"].endswith("_set_bypass_query_analysis"):
            op = q.call(BYPASS, q.OPTS + "set_bypass_auto_encryption", queryable=True, bypassAutoEncryption=True)
        yield replace(op, rules=(BYPASS,))


def key_read():
    return q.lookup([c.DEFAULT_ID])


def plain_docs(docs):
    event = q.event({"insert": q.COLL, "ordered": True, "documents": docs})
    return q.call(SEED, "mongoc_collection_insert_many", database=q.DB, collection=q.COLL, documents=docs,
                  plain=True, events=[event], result={"reply": Contains({"insertedCount": len(docs)})})


def missing(master):
    for op in c.configure(master, "local"):
        if op.request["api"].endswith("set_keyvault_namespace"):
            op = replace(op, rules=(ABSENT,), request={**op.request, "collection": "different"})
        yield op
    yield c.option("encrypt_opts_new")
    yield c.option("encrypt_opts_set_keyid", id=c.DEFAULT_ID)
    yield c.option("encrypt_opts_set_algorithm", algorithm=c.DETERMINISTIC)
    query = dict(key_read()["command"].fields, find="different")
    op = c.api.explicit("encrypt", ABSENT, command=query, value="string0", observeEncryptionError=True)
    yield replace(op, expect=Contains({"events": op.expect.fields["events"], "success": False,
                                       "error": Kind.POSITIVE, "clientEncryptionError": True,
                                       "message": TextIncludes((qe_equality.NO_KEYS,))}, ("value",)))
    yield c.option("encrypt_opts_destroy")
    yield c.option("destroy")
    yield replace(q.find({}, [], plain=True), rules=(ABSENT,))


def prepare(case, master, values):
    yield from c.configure(master, "local")
    alias = case.file == m.ALIAS
    if alias:
        yield c.option("encrypt_opts_new")
        yield c.option("encrypt_opts_set_keyaltname", keyAltName="altname")
        yield c.option("encrypt_opts_set_algorithm", algorithm=c.RANDOM)
        query = key_read()["command"].fields
        query["filter"] = {"$or": [{"_id": {"$in": []}}, {"keyAltNames": {"$in": ["altname"]}}]}
        yield c.option("encrypt", command=query, value="string0", expect={"value": Bind(RANDOM.name, RANDOM.kind)})
        yield c.option("encrypt_opts_destroy")
    else:
        docs = [*case.before(), *case.after()]
        used = {d[k] for d in docs for k in (m.FIELD, m.EQUIVALENT) if k in d}
        if case.file == m.BULK:
            used.update(("string0", "string1"))
        for n, item in enumerate(values):
            value = "string" + str(n)
            if value in used:
                expect = Bind(item.name, item.kind) if isinstance(item, Ref) else item
                yield from c.encrypt(c.DEFAULT_ID, value, expect, initial=n == 0)
        if random := next((d["random"] for d in docs if "random" in d), None):
            yield from c.encrypt(c.DEFAULT_ID, random, Bind(RANDOM.name, RANDOM.kind), randomized=True, initial=not used)
    yield c.option("destroy")


def read(case, values):
    if case.file == m.COMMAND:
        cmd = {"ping": 1}
        return q.call(READ, "mongoc_database_command_simple", database=q.DB, command=cmd, events=[q.event(cmd)],
                      result={"reply": ok()})
    match = case.encrypted_query(values)
    if case.file in (m.BASIC, m.BYPASS, m.FIND, m.MORE):
        if case.file in (m.BASIC, m.BYPASS):
            match = {"_id": 1} if case.file == m.BASIC else {}
            rows = case.after()
        else:
            rows = case.matched()
        opts = {"batchSize": 2} if case.file == m.MORE else {}
        command = {"find": q.COLL, "filter": match}
        if opts:
            command["batchSize"] = Number(2, True)
        events = [q.event(command), key_read()]
        if opts:
            events.append(q.event({"getMore": Kind.LIVE_CURSOR, "collection": q.COLL, "batchSize": Long(2)}))
        return q.call(READ, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL, filter=match,
                      opts=opts, events=events, result={"rows": Bag(rows)})
    if case.file == m.COUNT:
        cmd = {"aggregate": q.COLL, "cursor": {}, "pipeline": [{"$match": match},
               {"$group": {"_id": 1, "n": {"$sum": 1}}}]}
        return q.call(READ, "mongoc_collection_count_documents", database=q.DB, collection=q.COLL, filter=match,
                      events=[q.event(cmd)], result={"count": Long(len(case.matched()))})
    if case.file == m.DISTINCT:
        cmd = {"distinct": q.COLL, "query": match, "key": m.FIELD}
        expected = ok(values=sorted({r[m.FIELD] for r in case.matched()}))
        events = [q.event(cmd), key_read()]
    else:
        require(case.file == m.EXPLAIN, "classic read operation")
        cmd = {"explain": {"find": q.COLL, "filter": match}, "verbosity": "allPlansExecution"}
        expected = ok(queryPlanner=Contains({"namespace": q.NAMESPACE}),
                      executionStats=Contains({"nReturned": Number(len(case.matched()), True)}))
        events = [q.event(cmd), key_read()]
    return q.call(READ, "mongoc_database_command_simple", database=q.DB, command=cmd, events=events,
                  result={"reply": expected})

def insert(case, values):
    docs = case.insertions()
    opts = {}
    if case.file == m.BYPASS:
        opts["bypassDocumentValidation"] = True
    else:
        docs = [m.encode(doc, values, RANDOM) for doc in docs]
    cmd = {"insert": q.COLL, "documents": docs, "ordered": True, **opts}
    method = "insert_one" if len(docs) == 1 else "insert_many"
    args = {"document": docs[0]} if len(docs) == 1 else {"documents": docs}
    return q.call(WRITE, "mongoc_collection_" + method, database=q.DB, collection=q.COLL,
                  opts=opts, **args, events=[q.event(cmd)], result={"reply": Contains({"insertedCount": len(docs)})})


def update_command(query, change, *, multi=False):
    statement = Contains({"q": query, "u": change, "multi": True if multi else IfPresent(False),
                          "upsert": IfPresent(False)})
    return {"update": q.COLL, "ordered": True, "updates": [statement]}


def delete_command(query, *, multi=False):
    return {"delete": q.COLL, "ordered": True, "deletes": [{"q": query, "limit": 0 if multi else 1}]}


def write(case, values):
    file = case.file
    query = case.encrypted_query(values)
    matched = case.matched()
    args = {"database": q.DB, "collection": q.COLL, "filter": query}
    if file in m.MODIFYING:
        cmd = {"findAndModify": q.COLL, "query": query}
        if file == m.REMOVE:
            args["remove"] = cmd["remove"] = True
        else:
            args["update"] = cmd["update"] = case.encrypted_change(values, RANDOM)
        return q.call(MODIFY, "mongoc_collection_find_and_modify_with_opts", **args,
                      events=[q.event(cmd), key_read()], result={"reply": ok(value=matched[0])})
    if file == m.DELETE:
        method = "delete_many" if case.in_query else "delete_one"
        cmd = delete_command(query, multi=case.in_query)
        reply = Contains({"deletedCount": len(matched)})
    else:
        method = {m.MANY: "update_many", m.REPLACE: "replace_one", m.UPDATE: "update_one"}[file]
        args["update"] = case.encrypted_change(values, RANDOM)
        cmd = update_command(query, args["update"], multi=file == m.MANY)
        reply = Contains({"matchedCount": len(matched), "modifiedCount": len(matched), "upsertedCount": 0},
                         ("upsertedId",))
    return q.call(WRITE, "mongoc_collection_" + method, **args, events=[q.event(cmd)], result={"reply": reply})


def bulk(case, values):
    def api(method, *, events=(), result=None, **args):
        name = collection_bulk.CREATE if method == "create" else collection_bulk.PREFIX + method
        call = q.call(BULK, name, events=events, result=result, **args)
        return replace(call, expect=Contains({"events": list(events), **(result or {})}, ("error", "message")))

    docs = [m.encode(d, values, RANDOM) for d in case.insertions()]
    query = case.encrypted_query(values)
    change = case.encrypted_change(values, RANDOM)
    remove = {"$and": [{m.FIELD: {"$eq": values[1]}}, {"_id": {"$eq": 2}}]}
    yield api("create", collection=q.COLL, opts={"ordered": True}, result={"created": True})
    yield api("set_database", value=q.DB)
    for doc in docs:
        yield api("insert_with_opts", document=doc, opts={}, result={"queued": True})
    yield api("update_one_with_opts", document=change, selector=query, opts={}, result={"queued": True})
    yield api("remove_one_with_opts", selector=remove, opts={}, result={"queued": True})
    events = [q.event({"insert": q.COLL, "documents": docs, "ordered": True}),
              q.event(update_command(query, change)), q.event(delete_command(remove))]
    counts = Contains({"nInserted": 2, "nMatched": 1, "nModified": 1, "nRemoved": 1, "nUpserted": 0,
                       "writeErrors": IfPresent([])})
    yield api("execute", events=events, result={"server": Kind.POSITIVE, "reply": counts})
    yield api("destroy")


def program(case, inputs, *, mapped=False):
    require(supported(case), "the operation needs automatic query analysis")
    schema = qe_validator.schema()
    key, master, first = c.Provider(c.LOCAL).fixtures(inputs)
    require(key["_id"] == c.DEFAULT_ID, "schema UUID")
    if case.file == m.ALIAS:
        key = dict(key, keyAltNames=["altname", "another_altname"])
    values = [first, Ref("string1", Kind.ENCRYPTED), Ref("string2", Kind.ENCRYPTED)]
    steps = [q.plain(), *q.seed([key])]
    if case.file != m.COMMAND:
        steps.append(c.create(schema))
    if case.file == m.MISSING:
        return q.finish(case.label, [*steps, *missing(master)])
    steps.extend(configure(master, schema if mapped else None))
    if case.file != m.COMMAND:
        steps.extend(prepare(case, master, values))
    if initial := case.raw(values, RANDOM, initial=True):
        steps.append(plain_docs(initial))
    if case.file in (m.BASIC, m.BYPASS, m.INSERT, m.ALIAS):
        steps.append(insert(case, values))
    if case.file in (*m.MODIFYING, *m.REWRITE, m.DELETE):
        steps.append(write(case, values))
    if case.file == m.BULK:
        steps.extend(bulk(case, values))
    if case.file in (m.BASIC, m.BYPASS, m.FIND, m.COMMAND, m.EXPLAIN, m.COUNT, m.DISTINCT, m.MORE):
        steps.append(read(case, values))
    if case.file != m.COMMAND:
        raw = case.raw(values, RANDOM)
        warm = case.file in (m.BASIC, m.BYPASS, m.FIND, m.DISTINCT, m.EXPLAIN, m.MORE, *m.MODIFYING)
        keys = any(m.FIELD in d or "random" in d or m.EQUIVALENT in d or m.ALTERNATE in d for d in raw)
        events = [q.event({"find": q.COLL, "filter": {}})]
        if keys and not warm:
            events.append(key_read())
        steps.append(q.call(FINAL, "mongoc_collection_find_with_opts", database=q.DB, collection=q.COLL,
                            filter={}, events=events, result={"rows": Bag(case.after())}))
        steps.append(replace(q.find({}, Bag(raw), plain=True), rules=(FINAL,)))
    return q.finish(case.label + ("-mapped" if mapped else ""), steps)


def histories(inputs):
    plans = [program(case, inputs) for case in m.cases() if supported(case) and label(case) == case.label]
    return [*plans, program(m.Case(m.BYPASS), inputs, mapped=True)]
