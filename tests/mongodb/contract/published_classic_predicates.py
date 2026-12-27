"""Automatic encryption restrictions with separately runnable server controls."""

from mongo80 import classic as c, classic_predicates as predicates, qe_validator as validator, queryable as q
import published_classic as base
import published_classic_types as typed


QUERIES = "badQueries"
SCHEMAS = "badSchema"
OTHER = "coll_with_encrypted_id"
COMPARE = "Invalid match expression operator on encrypted field"
UNSUPPORTED = "Unsupported match expression operator for encryption"
BAD_TYPE = "Cannot encrypt element of type"
BASIC = {"aws": base.explicit.providers()["aws"]}


def bad_schemas():
    enc = c.property_rule(c.DEFAULT_ID, randomized=True)
    simple = {"properties": {c.FIELD: enc}}
    yield dict(simple, bsonType="array")
    yield {"properties": {"foo": {"properties": {"bar": enc}}}}
    yield {"properties": {c.FIELD: dict(enc, bsonType="object")}}
    yield {"anyOf": [simple]}


def schema_projection(inputs):
    names = ["with an encrypted field in an array", "without specifying parent object types",
             "with siblings of encrypt document", "with logical keywords"]
    entities, tests = [], []
    for i, schema in enumerate(bad_schemas()):
        entities.extend(typed.entities(i, schema))
        reason = "'encrypt' cannot be used in conjunction with 'bsonType'" if i == 2 else "Invalid schema"
        op = base.operation("insertOne", {"document": {"_id": 1, c.FIELD: "string0"}}, owner="coll" + str(i),
                            error=reason)
        tests.append({"description": "Schema " + names[i], "operations": [op], "outcome": [base.records([])]})
    return base.qe.ejson({"description": SCHEMAS, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
                          "createEntities": entities, "initialData": base.seed(None, [base.aws_key(inputs)]),
                          "tests": tests})


def queries():
    def single(title, method, args, explanation, owner="coll"):
        op = base.operation(method, args, error=explanation, owner=owner)
        return {"description": title, "operations": [op]}

    for name, value in (("$text", {"$search": "search text"}), ("$where", {"$code": "function() { return true }"})):
        yield single(name + " unconditionally fails", "find", {"filter": {name: value}}, UNSUPPORTED)
    for group, examples in predicates.matches():
        ops = []
        for test in examples:
            operator = next(iter(test))
            found = [{"_id": i + 1, c.FIELD: "string" + str(i)} for i in (0, 1)] if operator in ("$eq", "$in") else []
            error = predicates.NEAR if operator in ("$near", "$nearSphere") else None
            ops.append(base.operation("find", {"filter": {predicates.PLAIN: test}},
                                      result=None if error else found, error=error))
            reason = {"$eq": "Illegal equality to null predicate for encrypted field",
                      "$in": "Illegal equality to null inside $in against an encrypted field"}.get(operator, COMPARE)
            ops.append(base.operation("find", {"filter": {c.FIELD: test}}, error=reason))
        yield {"description": group + " operators succeed on unencrypted, error on encrypted", "operations": ops}
    for op, value in predicates.MODIFIERS.items():
        title = op + " succeeds on unencrypted, error on encrypted"
        plain = predicates.modifier(op, value)
        first = base.operation("updateOne", plain, result=predicates.counts(op))
        denied = predicates.modifier(op, value, c.FIELD)
        name = "$inc and $mul" if op in ("$inc", "$mul") else "$max and $min" if op in ("$max", "$min") else op
        second = base.operation("updateOne", denied, error=name + " not allowed on encrypted values")
        yield {"description": title, "operations": [first, second]}
    yield single("array filters on encrypted fields does not error in mongocryptd, but errors in mongod",
                 "updateOne", predicates.array_filter(), predicates.ARRAY)
    first = base.operation("updateOne", predicates.positional(), result=predicates.counts("$", matched=0))
    second = base.operation("updateOne", predicates.positional(c.FIELD, "abc"),
                            error="Cannot encrypt fields below '$' positional update operator")
    yield {"description": "positional operator succeeds on unencrypted, errors on encrypted", "operations": [first, second]}
    yield single("an update that would produce an array on an encrypted field errors",
                 "updateOne", predicates.modifier("$set", [1, 2], c.FIELD), BAD_TYPE)
    yield single("an insert with encrypted field on _id errors", "insertOne", {"document": {"_id": 1}},
                 "Invalid schema containing the 'encrypt' keyword.", OTHER)
    yield single("an insert with an array value for an encrypted field fails", "insertOne",
                 {"document": {c.FIELD: ["123", "456"]}}, BAD_TYPE)
    yield single("an insert with a Timestamp(0,0) value in the top-level fails", "insertOne",
                 {"document": {"random": {"$timestamp": {"t": 0, "i": 0}}}},
                 "A command that inserts cannot supply Timestamp(0, 0) for an encrypted")
    yield single("distinct with the key referring to a field where the keyID is a JSON Pointer errors",
                 "distinct", {"filter": {}, "fieldName": "encrypted_w_altname"},
                 "The distinct key is not allowed to be marked for encryption with a non-UUID keyId")

def query_projection(inputs):
    entities = list(base.entities(base.automatic(BASIC)))
    entities.append({"collection": {"id": OTHER, "database": "db", "collectionName": OTHER}})
    data = base.seed(validator.schema(), [base.aws_key(inputs)], predicates.initial(inputs))
    special = {"properties": {"_id": c.property_rule(c.DEFAULT_ID)}}
    data.insert(1, {"databaseName": q.DB, "collectionName": OTHER, "documents": [],
                    "createOptions": {"validator": {"$jsonSchema": special}}})
    return base.qe.ejson({"description": QUERIES, "schemaVersion": "1.25", "runOnRequirements": base.REQUIREMENTS,
                          "createEntities": entities, "initialData": data, "tests": list(queries())})


def cases(inputs, root=None):
    from mongo80 import classic_storage
    for file, project in ((QUERIES, query_projection), (SCHEMAS, schema_projection)):
        model = project(inputs)
        if root is not None:
            base.qe.v.exact(base.read(root, file), model)
        for i, test in enumerate(model["tests"]):
            item = base.entry(model, i, "classic_restrictions", ["automaticQueryAnalysis", "aws"])
            if file == QUERIES and 2 <= i <= 17:
                if i <= 5:
                    label = predicates.READ
                    ops = list(range(0, len(test["operations"]), 2))
                else:
                    op = (*predicates.MODIFIERS, "array", "$")[i - 6]
                    label, ops = predicates.name(op), [0]
                item.update(controlHistory="qe-" + label, controlOperations=ops)
            elif file == QUERIES:
                item.update(controlHistory="qe-control-restriction-" + classic_storage.SELECTION[i],
                            controlOperations=[0])
            else:
                item.update(controlHistory="qe-control-schema-string", controlOperations=[0])
            yield item
