"""Typed postimages for expression-valued updates and later no-op copies."""

from . import find_expressions, placement, writes
from .client import Client
from .model import Model
from .terms import Bind, Contains, IfPresent, Number, Ref, Step, ok, require, same_pattern


PREFIX = "computed_update_expr_"
RULE = "write.computed_pipeline"
CLIENT = "client.computed_pipeline"
FIELDS = ("priorValue", "nextValue", "valueCopy", "selected")
SORT = {"_id": 1}


def inputs(row, fields):
    require(row["_id"] == 1 and set(row).isdisjoint(FIELDS), "fresh update paths")
    expression, = fields.values()
    assignments = {"nextValue.value": expression, "priorValue": "$nextValue"}
    copy = {"$set": {"valueCopy": "$nextValue"}}
    rows = [dict(row, nextValue=1, selected=True), dict(row, _id=2, nextValue={"seed": 2}, selected=True),
            {"_id": 3, "selected": False}]
    return rows, [{"$set": assignments}, copy]


def postconditions(rows, stages):
    """A predicate may describe a set order, a numeric family or a random value."""
    changed, unchanged = [], []
    rules = {"write.pipeline", "stage.set", "update.counts", "update.multi", RULE}
    for row in rows[:2]:
        current = [row]
        for stage in stages:
            current = writes.transform(current, "$set", stage["$set"], rules, {})
        result, = current
        next_value = result["nextValue"]
        # Fresh fields force a modification regardless of the expression's result.
        saved = {} if row["_id"] == 1 else {"seed": 2}
        require("value" in next_value and {k: v for k, v in next_value.items() if k != "value"} == saved
                and result["priorValue"] == row["nextValue"]
                and same_pattern(next_value, result["valueCopy"]), "parallel assignment and subsequent copy")
        name = "stored" + str(row["_id"])
        # Bind a fully checked document. Even an unordered result has a definite
        # BSON array order once stored. A copy must preserve that order.
        changed.append(dict(result, nextValue=Bind(name, next_value), valueCopy=Ref(name)))
        unchanged.append(dict(result, nextValue=Ref(name), valueCopy=Ref(name)))
    return changed + rows[2:], unchanged + rows[2:], rules


def history(symbol, records, fields, *, driver):
    item, = records
    rows, stages = inputs(item, fields)
    first, later, expanded = postconditions(rows, stages)
    name = PREFIX + symbol[1:]
    model = Client(name) if driver else Model(name, name)
    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": name, "documents": rows})
    for many, select, change, expected, rules in (
            (True, {"selected": True}, stages, first, expanded),
            (False, {"_id": 1}, stages[-1:], later, {"write.pipeline", "stage.set", "expr.path", "update.counts", RULE})):
        op = {"q": select, "u": change, "multi": many}
        matched, modified = (2, 2) if many else (1, 0)
        if driver:
            method = "update_many" if many else "update_one"
            if not many:
                op["multi"] = IfPresent(False)
            statement = Contains({**op, "upsert": IfPresent(False)}, ("arrayFilters", "hint", "collation"))
            command = {"update": model.collection, "updates": [statement]}
            counts = {"matchedCount": matched, "modifiedCount": modified, "upsertedCount": 0}
            model.call(method, {"filter": select, "update": change},
                       ("client.update", "client.update_pipeline", CLIENT), [command],
                       reply=Contains(counts, ("upsertedId", "writeErrors", "writeConcernError")))
            read = {"find": model.collection, "filter": {}, "sort": SORT}
            model.call("find_with_opts", {"filter": {}, "opts": {"sort": SORT}},
                       ("client.find", CLIENT), [read], rows=expected)
        else:
            cmd = {"update": name, "updates": [op], "$db": "contract"}
            result = ok(n=Number(matched, True), nModified=Number(modified, True))
            result = Contains(result.fields, (*result.absent, "upserted"))
            model.steps.append(Step(tuple(sorted(rules | {"wire.frame", "wire.body"})), cmd, result))
            read = {"find": name, "sort": SORT, "$db": "contract"}
            evidence = ("wire.frame", "wire.body", "wire.bson", "cursor.end", "cursor.reply", "find.read",
                        "query.sort", RULE)
            model.steps.append(Step(evidence, read, placement.cursor(expected, "contract." + name)))
    return model.finish()


def histories():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=False)


def clients():
    for symbol, (rows, fields) in find_expressions.examples():
        yield history(symbol, rows, fields, driver=True)
