"""Array modifiers and one positional component in a deterministic update."""

from copy import deepcopy

from . import write_paths
from .predicate import condition, equals, predicate
from .query import fields, literal, nat, simple
from .terms import require

ARRAY = {"$push", "$addToSet", "$pull", "$pullAll", "$pop"}


def array_change(name, value, rules):
    if name == "$push":
        rules.add("modify.push")
        if type(value) is dict:
            fields(value, ["$each"], ["$position", "$sort", "$slice"])
            require(type(value["$each"]) is list, "expected $each array")
            items = [literal(v) for v in value["$each"]]
            position = nat(value["$position"]) if "$position" in value else None
            direction = value.get("$sort")
            if "$sort" in value:
                require(type(direction) is int and direction in (1, -1), "whole-array sort")
            size = value.get("$slice")
            require("$slice" not in value or type(size) is int, "integral slice")
        else:
            items = [literal(value)]
            position = direction = size = None

        def push(xs):
            start = len(xs) if position is None else position
            result = xs[:start] + items + xs[start:]
            if direction:
                require(all(type(v) is int for v in result), "int32 elements required for sort")
                result.sort(reverse=direction < 0)
            if size is not None:
                result = result[:size] if size >= 0 else result[size:]
            return result

        return push
    if name == "$pop":
        rules.add("modify.pop")
        require(type(value) is int and value in (-1, 1), "pop direction")
        return lambda xs: xs[1:] if value == -1 else xs[:-1]
    if name == "$addToSet":
        rules.add("modify.set_add")
        if type(value) is dict:
            fields(value, ["$each"])
            require(type(value["$each"]) is list, "expected $each array")
            items = [literal(v) for v in value["$each"]]
        else:
            items = [literal(value)]

        def add(xs):
            result = list(xs)
            for v in items:
                if not any(equals(v, item) for item in result):
                    result.append(v)
            # The manual does not promise an order. Keep only deterministic
            # cases where all resulting members have the same value.
            require(all(equals(x, result[0]) for x in result), "unspecified set order")
            return result

        return add
    rules.add("modify.pull")
    if name == "$pullAll":
        require(type(value) is list, "expected list for $pullAll")
        items = [literal(v) for v in value]
        return lambda xs: [x for x in xs if not any(equals(x, item) for item in items)]
    require(name == "$pull", "unknown modifier")
    if type(value) is dict and any(not k.startswith("$") for k in value):
        match = predicate(value, rules)
        return lambda xs: [x for x in xs if not (type(x) is dict and match(x))]
    matches = condition(value, rules)
    return lambda xs: [x for x in xs if not matches([x])]


def compile_change(update, selector, filters, rules):
    require(len(update) == 1, "one array or nested modification at a time")
    name, args = next(iter(update.items()))
    require(type(args) is dict and len(args) == 1, "one target path")
    path, arg = next(iter(args.items()))
    key, *tail = path.split(".")
    simple(key)
    require(key != "_id", "immutable identifier")
    if name in ARRAY:
        require(not tail and filters is None, "simple array modifier target")
        transform = array_change(name, arg, rules)

        def change(row, inserting=False):
            require(not inserting and (key in row or name in ("$push", "$addToSet")),
                    "array target missing")
            old = row.get(key, [])
            require(type(old) is list, "array target required")
            return {**row, key: transform(old)}

        return change

    require(tail and name in ("$set", "$inc", "$unset"), "unmodeled dotted modifier")
    if not (arg is None and name == "$set" and not tail[0].startswith("$")):
        literal(arg)
    if not tail[0].startswith("$"):
        require(name in ("$set", "$unset") and filters is None, "ordinary dotted set or unset")
        for part in tail:
            simple(part)
        remove = name == "$unset"
        rules.add("path.unset" if remove else "modify.path")

        def dotted(row, inserting=False):
            return write_paths.modify(row, (key, *tail), arg, remove, rules)

        return dotted

    require(name in ("$set", "$inc"), "positional set or increment")
    position = tail[0]
    require(len(tail) <= 2, "one level below the array")
    child = simple(tail[1]) if len(tail) == 2 else None
    if position == "$":
        require(filters is None and key in selector and type(selector[key]) in (int, str),
                "positional update requires direct equality")
        rules.add("modify.position")

        def selected(v):
            return equals(v, selector[key])
    elif position == "$[]":
        require(filters is None, "all elements requires no array filter")
        rules.add("modify.position")

        def selected(v):
            return True
    else:
        require(position.startswith("$[") and position.endswith("]"), "bad placeholder")
        identifier = position[2:-1]
        require(identifier.isascii() and identifier.isalnum() and identifier[0].islower(),
                "invalid identifier")
        require(type(filters) is list and len(filters) == 1 and type(filters[0]) is dict
                and filters[0] and all(p.split(".")[0] == identifier for p in filters[0]),
                "exactly one corresponding array filter required")
        matches = predicate(filters[0], rules)
        rules.add("modify.filtered")

        def selected(v):
            return matches({identifier: v})

    def edit(old):
        if name == "$set":
            return arg
        require(type(arg) is int and type(old) is int, "int32 arithmetic required")
        return literal(old + arg)

    def positional(row, inserting=False):
        require(not inserting and type(row.get(key)) is list, "positional update needs an array")
        result = deepcopy(row)
        for i, value in enumerate(result[key]):
            if not selected(value):
                continue
            if child is not None:
                require(type(value) is dict, "expected an array of objects")
                value[child] = edit(value.get(child, 0))
            else:
                result[key][i] = edit(value)
            if position == "$":
                break
        return result

    return positional
