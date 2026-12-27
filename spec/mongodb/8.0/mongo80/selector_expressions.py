"""Read and mutate complementary row sets selected by the same aggregation expression."""

from . import expressions, find_expressions, placement
from .client import Client
from .model import Model
from .terms import Bag, Contains, IfPresent, Kind, Number, Step, ok, require


PREFIX = "selection_expr_"
RULE = "selector.computed"
CLIENT = "client.computed_selector"
SORT = {"_id": 1}
CHANGE = {"$set": {"changed": True}}


def literal(value):
    """Numeric equality ignores width, including inside arrays and documents."""
    if isinstance(value, Number):
        return value.value
    if type(value) is dict:
        return {k: literal(v) for k, v in value.items()}
    if type(value) is list:
        return [literal(v) for v in value]
    return value


def criterion(value, positive):
    """Use a field operand whose type or value makes the decision unambiguous."""
    operand = "$$computed"
    if value is Kind.UNIT_DOUBLE:
        # A single draw must be in range for either endpoint convention.
        body = {"$and": [{"$eq": [{"$type": operand}, "double"]},
                         {"$gte": [operand, 0]}, {"$lte": [operand, "$reference"]}]}
        return body, 1 if positive else -1, [0.0, 1.0]
    if isinstance(value, Bag):
        members = literal(value.members)
        require(members and all(type(x) is int for x in members) and len(set(members)) == len(members),
                "nonempty distinct integer result")
        body = {"$and": [{"$setEquals": [operand, "$reference"]},
                         {"$eq": [{"$size": operand}, {"$size": "$reference"}]}]}
        return body, members if positive else [], [members, members[::-1]]
    require(value is not None and value is not expressions.MISSING, "nonnull expression control")
    return {"$eq": [operand, "$reference"]}, literal(value) if positive else None, [literal(value)]


def partition(source, expr):
    """Evaluate the formal expression for each input before constructing the requests."""
    require(source["_id"] == 1 and {"reference", "changed"}.isdisjoint(source), "fresh comparison paths")
    rows, rules, body = [], {"expr.let"}, None
    for index in (1, 2, 3):
        row = dict(source, _id=index)
        value = expressions.value(expr, row, rules)
        condition, reference, representatives = criterion(value, index != 2)
        require(body is None or body == condition, "same comparison for all rows")
        body = condition
        row["reference"] = reference
        changed = dict(row, changed=True) if index != 2 else row
        for state in (row, changed):
            observed = expressions.value(expr, state, rules)
            require(value == observed, "predicate input preserved")
            for item in representatives:
                result = expressions.value(body, state, rules, {"computed": item})
                require(result is (index != 2), "complementary decisions")
        rows.append(row)
    comparison = {"$let": {"vars": {"computed": expr}, "in": body}}
    return rows, {"$expr": comparison}, {"$expr": {"$not": [comparison]}}, rules


def history(symbol, records, fields, *, driver):
    source, = records
    expr, = fields.values()
    rows, yes, no, rules = partition(source, expr)
    name = PREFIX + symbol[1:]
    model = Client(name) if driver else Model(name, name)
    collection = model.collection

    def command(request, reply, keys):
        required = keys | {RULE, "wire.frame", "wire.body"}
        model.steps.append(Step(tuple(sorted(required)), {**request, "$db": "contract"}, reply))

    def read(query, expected):
        cmd = {"find": collection, "filter": query, "sort": SORT}
        if driver:
            model.call("find_with_opts", {"filter": query, "opts": {"sort": SORT}},
                       ("client.find", CLIENT), [cmd], rows=expected)
        else:
            keys = {"wire.bson", "query.sort", "cursor.reply", "cursor.end", "find.read"}
            if query:
                keys.update(rules | {"read.expression"})
                if query == no:
                    keys.add("expr.not")
            command(cmd, placement.cursor(expected, "contract." + collection), keys)

    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": collection, "documents": rows})
    read(yes, rows[::2])
    read(no, rows[1:2])
    operation = {"q": yes, "u": CHANGE, "multi": True}
    if driver:
        update = Contains({**operation, "upsert": IfPresent(False)}, ("hint", "arrayFilters", "collation"))
        reply = Contains({"matchedCount": 2, "modifiedCount": 2, "upsertedCount": 0},
                         ("upsertedId", "writeErrors", "writeConcernError"))
        model.call("update_many", {"filter": yes, "update": CHANGE}, ("client.update", CLIENT),
                   [{"update": collection, "updates": [update]}], reply=reply)
    else:
        result = ok(n=Number(2, True), nModified=Number(2, True))
        command({"update": collection, "updates": [operation]}, Contains(result.fields, (*result.absent, "upserted")),
                rules | {"write.expression", "update.counts", "update.multi", "modify.set"})
    updated = [dict(rows[0], changed=True), rows[1], dict(rows[2], changed=True)]
    read({}, updated)
    remove = {"delete": collection, "deletes": [{"q": no, "limit": 0}]}
    if driver:
        model.call("delete_many", {"filter": no}, ("client.delete", CLIENT), [remove],
                   reply=Contains({"deletedCount": 1}, ("writeErrors", "writeConcernError")))
    else:
        command(remove, ok(n=Number(1, True)), rules | {"write.expression", "expr.not", "delete.many"})
    read({}, updated[::2])
    return model.finish()


def histories():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=False)


def clients():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=True)
