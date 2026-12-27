"""Public automatic CRUD contracts derived from the plaintext state transitions."""

from mongo80 import classic as c, classic_crud as m, qe_equality as eq, qe_validator as validator, queryable as q
import published_classic as base
import published_classic_predicates as predicates


TITLES = {
    m.AGG: ("", "", "", "Database aggregate should fail"),
    m.BASIC: ("Insert with deterministic encryption, then find it", "Insert with randomized encryption, then find it"),
    m.BULK: ("Bulk write with encryption",),
    m.BYPASS: ("Insert with bypassAutoEncryption", "Insert with bypassAutoEncryption for local schema"),
    m.COMMAND: ("ping is bypassed", "kill op is not bypassed"),
    m.COUNT: ("Count with deterministic encryption", "Count fails when filtering on a random encrypted field"),
    m.DELETE: ("deleteOne with deterministic encryption", "deleteMany with deterministic encryption"),
    m.DISTINCT: ("distinct with deterministic encryption", "Distinct fails when filtering on a random encrypted field"),
    m.EXPLAIN: ("Explain a find with deterministic encryption",),
    m.FIND: ("Find with deterministic encryption", "Find with $in with deterministic encryption",
             "Find fails when filtering on a random encrypted field"),
    m.MORE: ("getMore with encryption",),
    m.INSERT: ("insertOne with encryption", "insertMany with encryption"),
    m.ALIAS: ("Insert with encryption using key alt name", "Replace with key alt name fails"),
    m.MISSING: ("Insert with encryption on a missing key",),
    m.REPLACE: ("replaceOne with encryption",),
    m.MANY: ("updateMany with deterministic encryption", "updateMany fails when filtering on a random field"),
    m.UPDATE: ("updateOne with deterministic encryption", "updateOne fails when filtering on a random field",
               "$unset works with an encrypted field", "$rename works if target value has same encryption options",
               "$rename fails if target value has different encryption options",
               "an invalid update (no $ operators) is validated and errors"),
    **{method: (method + " with deterministic encryption",) for method in m.MODIFYING}}
PLAIN = (m.INSERT, m.ALIAS, *m.REWRITE)
EXPLICIT_PLAIN = (m.BASIC, m.BULK)
READ = (m.FIND, m.MORE, m.COUNT, m.DISTINCT)
HAVE_OUTCOME = (m.ALIAS, m.MISSING, m.DELETE, m.DISTINCT, m.EXPLAIN, m.FIND, *m.MODIFYING, m.MORE, m.BYPASS)
COMMAND_ERROR = "command not supported for auto encryption: "


def header(inputs, file):
    opts = base.automatic(predicates.BASIC)
    if file == m.BYPASS:
        opts["bypassAutoEncryption"] = True
    if file == m.MISSING:
        opts["keyVaultNamespace"] = q.vault.DB + ".different"
    entities = base.entities(opts, plain=file in (*PLAIN, *EXPLICIT_PLAIN), observe_plain=file in EXPLICIT_PLAIN)
    requirements = base.REQUIREMENTS
    if file == m.EXPLAIN:
        requirements = [dict(requirements[0], minServerVersion="7.0.0")]
    key = base.aws_key(inputs)
    values = inputs[0]["classicAWS"]
    first = m.Case(file, 3 if file == m.AGG else 0)
    docs = first.raw(values["equal"], values["random"], initial=True)
    schema = None if file == m.COMMAND else validator.schema()
    return {"description": file, "schemaVersion": "1.25", "runOnRequirements": requirements,
            "createEntities": list(entities), "initialData": base.seed(schema, [key], docs)}


def operation_error(case):
    file, i = case.file, case.index
    if case.random_query:
        return m.RANDOM_ERROR
    if file == m.MISSING:
        return eq.NO_KEYS
    if file == m.ALIAS and i:
        return "A non-static (JSONPointer) keyId is not supported"
    if file == m.COMMAND and i:
        return COMMAND_ERROR + "killOp"
    if file == m.UPDATE and i == 4:
        return "$rename between two encrypted fields must have the same metadata or both be unencrypted"
    if file == m.UPDATE and i == 5:
        return ""
    return None


def bulk(case):
    requests = [{"insertOne": {"document": d}} for d in case.insertions()]
    requests.append({"updateOne": {"filter": case.query(), "update": case.change()}})
    requests.append({"deleteOne": {"filter": {"$and": [{m.FIELD: "string1"}, {"_id": 2}]}}})
    return {"ordered": True, "requests": requests}


def operations(case, raw):
    file, i = case.file, case.index
    err = operation_error(case)
    op = base.operation
    if file == m.AGG:
        steps = [{"$currentOp": {"allUsers": False, "idleConnections": False, "localOps": True}},
                 {"$match": {"command.aggregate": {"$eq": 1}}}, {"$project": {"command": 1}},
                 {"$project": {"command.lsid": 0}}]
        yield op("aggregate", {"pipeline": steps}, owner="db", error="non-collection " + COMMAND_ERROR + "aggregate")
    elif file in (m.COMMAND, m.EXPLAIN):
        if file == m.COMMAND:
            cmd = {"killOp": 1, "op": 1234} if i else {"ping": 1}
        else:
            cmd = {"explain": {"find": q.COLL, "filter": case.query()}}
        yield op("runCommand", {"commandName": next(iter(cmd)), "command": cmd}, owner="db", error=err)
    elif file in READ:
        args = {"filter": case.query()}
        result = None if err else case.matched()
        method = "find"
        if file == m.MORE:
            args["batchSize"] = 2
        if file == m.DISTINCT:
            args["fieldName"] = m.FIELD
            method = file
            result = None if err else sorted({doc[m.FIELD] for doc in result})
        if file == m.COUNT:
            method = "countDocuments"
            result = None if err else len(result)
        yield op(method, args, result=result, error=err)
    elif file == m.DELETE:
        yield op("deleteMany" if i else "deleteOne", {"filter": case.query()},
                 result={"deletedCount": len(case.matched())})
    elif file in m.MODIFYING:
        args = {"filter": case.query()}
        if file != m.REMOVE:
            args["replacement" if file == m.CHANGE else "update"] = case.change()
            args["returnDocument"] = "Before"
        yield op(file, args, result=None if file == m.REMOVE else case.matched()[0])
    elif file == m.BULK:
        yield op("bulkWrite", bulk(case))
    elif file in m.REWRITE or file == m.ALIAS and i:
        alias = file == m.ALIAS
        args = {"filter": {} if alias else case.query(), "replacement" if file == m.REPLACE else "update": case.change()}
        if alias:
            args["upsert"] = True
        size = 0 if err is not None else len(case.matched())
        counts = {"matchedCount": size, "modifiedCount": size, "upsertedCount": 0}
        yield op(m.UPDATE if alias else file, args, result=counts if err is None else None, error=err)
    else:
        docs = case.insertions()
        args = {"documents": docs} if len(docs) > 1 else {"document": docs[0]}
        if file == m.BYPASS:
            args["bypassDocumentValidation"] = True
        yield op("insertMany" if len(docs) > 1 else "insertOne", args, error=err)
    if file in (m.BASIC, m.BYPASS):
        yield op("find", {"filter": {"_id": 1} if file == m.BASIC else {}}, result=case.after())
    if file == m.BULK or file == m.BASIC and i or file == m.INSERT or file in (m.ALIAS, *m.REWRITE) and not i:
        yield op("find", {"filter": {}}, owner="coll_unencrypted", result=raw)

def lookup(case):
    query = q.lookup([c.DEFAULT_ID])["command"].fields
    if case.file == m.MISSING:
        query["find"] = "different"
    if case.file == m.ALIAS:
        query["filter"] = {"$or": [{"_id": {"$in": []}}, {"keyAltNames": {"$in": ["altname"]}}]}
    return query


def events(case, values):
    file, i = case.file, case.index
    if file == m.COMMAND:
        yield {"ping": 1}
        return
    if file != m.BYPASS:
        yield c.metadata()["command"].fields
    if file == m.MORE:
        yield {"find": q.COLL, "batchSize": 2}
        yield lookup(case)
        yield {"getMore": {"$$type": ["int", "long"]}, "collection": q.COLL, "batchSize": 2}
        return
    if file != m.BYPASS and not (file == m.UPDATE and i in (2, 3)):
        yield lookup(case)
    if file == m.MISSING:
        return
    query = case.encrypted_query(values)
    if file in (m.BASIC, m.BULK, m.INSERT, m.ALIAS, m.BYPASS):
        docs = case.insertions()
        if file != m.BYPASS:
            docs = [m.encode(d, values, base.BINARY) for d in docs]
        yield {"insert": q.COLL, "documents": docs, "ordered": True}
        if file in (m.BASIC, m.BYPASS):
            yield {"find": q.COLL, "filter": {"_id": 1} if file == m.BASIC else {}}
            if file == m.BYPASS:
                yield lookup(case)
    if file in (*m.REWRITE, m.BULK):
        multi, upsert = file == m.MANY, False
        if file == m.UPDATE and i in (2, 3):
            multi, upsert = ({"$$unsetOrMatches": False} for _ in range(2))
        modification = case.encrypted_change(values, base.BINARY)
        statement = {"q": query, "u": modification, "multi": multi, "upsert": upsert}
        yield {"update": q.COLL, "ordered": True, "updates": [statement]}
    if file in (m.DELETE, m.BULK):
        if file == m.BULK:
            query = {"$and": [{m.FIELD: {"$eq": values[1]}}, {"_id": {"$eq": 2}}]}
        yield {"delete": q.COLL, "ordered": True, "deletes": [{"q": query, "limit": 0 if i else 1}]}
    if file in m.MODIFYING:
        args = {"remove": True} if file == m.REMOVE else {"update": case.encrypted_change(values, base.BINARY)}
        yield {"findAndModify": q.COLL, "query": query, **args}
    if file == m.COUNT:
        one = {"$const": 1}
        yield {"aggregate": q.COLL, "cursor": {}, "pipeline": [{"$match": query},
               {"$group": {"_id": one, "n": {"$sum": one}}}]}
    if file == m.DISTINCT:
        yield {"distinct": q.COLL, "key": m.FIELD, "query": query}
    if file in (m.FIND, m.EXPLAIN):
        cmd = {"find": q.COLL, "filter": query}
        yield cmd if file == m.FIND else {"explain": cmd, "verbosity": "allPlansExecution"}


def project(case, inputs):
    file, i = case.file, case.index
    values = inputs[0]["classicAWS"]
    raw = case.raw(values["equal"], values["random"] if file == m.FIND else base.BINARY)
    test = {"description": TITLES[file][i], "operations": list(operations(case, raw))}
    if not case.rejected or file == m.MISSING:
        test["expectEvents"] = base.events(list(events(case, values["equal"])))
    if ((file in HAVE_OUTCOME and not case.rejected and file != m.ALIAS)
            or file == m.BASIC and not i or file == m.UPDATE and i in (2, 3)
            or file == m.MISSING or file == m.ALIAS and i):
        test["outcome"] = [base.records(raw)]
    return base.qe.ejson(test)


def cases(inputs, root=None):
    from mongo80 import classic_live as local
    for file in m.FILES:
        metadata = base.qe.ejson(header(inputs, file))
        examples = [case for case in m.cases() if case.file == file]
        tests = {case.index: project(case, inputs) for case in examples}
        if root is not None:
            data = base.read(root, file)
            source = data.pop("tests")
            base.qe.v.exact(data, metadata)
            # The three skipped aggregate tests are outside the gated inventory.
            included = {i: test for i, test in enumerate(source) if "skipReason" not in test}
            base.qe.v.exact(included, tests)
        for case in examples:
            requirements = ["aws"] if file == m.BYPASS else ["automaticQueryAnalysis", "aws"]
            history = local.label(case) if local.supported(case) else None
            model = {**metadata, "tests": tests}
            item = base.entry(model, case.index, "classic_crud", requirements, history, "classicCRUD")
            if file == m.COMMAND and case.index == 1:
                from mongo80 import crypt_commands
                probe = crypt_commands.history()
                command = item["operations"][0]
                base.qe.v.exact(command["arguments"]["command"], probe.steps[1].request["contextInput"])
                base.qe.v.exact(command["expectError"]["errorContains"], crypt_commands.ERROR)
                item.update(explicitHistory=probe.name, explicitCheck="commandClassification")
            if history is None and file != m.COMMAND:
                label = "qe-control-" + case.label
                if case.file == m.UPDATE and case.index == 5:
                    item.update(explicitHistory=label, explicitCheck="clientArgument")
                else:
                    item.update(controlHistory=label, controlOperations=[0])
            yield item
