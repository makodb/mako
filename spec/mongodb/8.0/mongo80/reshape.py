"""Read-only document transformations shared by pipeline contexts."""

from .expressions import value
from .project_paths import render
from .query import fields
from .terms import require


def projection(rows, spec, rules, scope):
    return render(rows, spec, rules, scope, "$project")


def transform(rows, stage, arg, rules, scope):
    if stage == "$project":
        return projection(rows, arg, rules, scope)
    if stage == "$unset":
        names = [arg] if type(arg) is str else arg
        require(type(names) is list and names and all(type(k) is str for k in names), "nonempty unset")
        return render(rows, dict.fromkeys(names, 0), rules, scope, stage)
    if stage in ("$set", "$addFields"):
        require(type(arg) is dict, "field expressions required")
        return render(rows, arg, rules, scope, stage) if arg else rows
    if stage == "$replaceRoot":
        fields(arg, ["newRoot"])
        arg = arg["newRoot"]
    else:
        require(stage == "$replaceWith", "not a reshaping stage")
    output = [value(arg, row, rules, scope) for row in rows]
    require(all(type(doc) is dict for doc in output), "document-valued replacement required")
    return output
