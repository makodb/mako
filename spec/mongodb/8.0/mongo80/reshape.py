"""Read-only document transformations shared by pipeline contexts."""

from .expressions import MISSING, value
from .query import fields, project, simple
from .terms import require


def assign(output, key, item):
    simple(key)
    if item is MISSING:
        output.pop(key, None)
    else:
        output[key] = item


def flag(v):
    return type(v) in (int, bool) and v in (0, 1)


def projection(rows, spec, rules, scope):
    require(type(spec) is dict and spec, "nonempty projection")
    if all(flag(v) for v in spec.values()):
        return project(rows, {k: int(v) for k, v in spec.items()}, rules)
    rules.add("stage.computed")
    for k, v in spec.items():
        simple(k)
        require(type(v) is not int or flag(v), "literal number requires $literal")
        require(k == "_id" or not flag(v) or v, "cannot combine exclusion and computation")
        require(type(v) is not dict or any(key.startswith("$") for key in v),
                "nested projection not modeled")
    output = []
    for row in rows:
        doc = {"_id": row["_id"]} if "_id" in row and "_id" not in spec else {}
        for key, expr in spec.items():
            if flag(expr):
                if expr and key in row:
                    doc[key] = row[key]
            else:
                assign(doc, key, value(expr, row, rules, scope))
        output.append(doc)
    return output


def transform(rows, stage, arg, rules, scope):
    if stage == "$project":
        return projection(rows, arg, rules, scope)
    if stage == "$unset":
        names = [arg] if type(arg) is str else arg
        require(type(names) is list and names, "nonempty unset")
        names = {simple(k) for k in names}
        return [{k: v for k, v in row.items() if k not in names} for row in rows]
    if stage in ("$set", "$addFields"):
        require(type(arg) is dict, "field expressions required")
        output = []
        for row in rows:
            doc = dict(row)
            for key, expr in arg.items():
                assign(doc, key, value(expr, row, rules, scope))
            output.append(doc)
        return output
    if stage == "$replaceRoot":
        fields(arg, ["newRoot"])
        arg = arg["newRoot"]
    else:
        require(stage == "$replaceWith", "not a reshaping stage")
    output = [value(arg, row, rules, scope) for row in rows]
    require(all(type(doc) is dict for doc in output), "document-valued replacement required")
    return output
