"""All-elements and named positional paths in one ordinary modifier update."""

from copy import deepcopy

from . import collation
from .predicate import LOGIC
from .query import simple
from .terms import require


class Conflict(Exception):
    """Two selected changes cannot be applied to the same document."""


def active(update):
    return type(update) is dict and any(
        type(spec) is dict and any(type(k) is str and ".$[" in k for k in spec)
        for spec in update.values())


def unbound_assignment(update):
    """One integer assignment to a single named component, without arrayFilters."""
    if (type(update) is not dict or set(update) != {"$set"} or type(update["$set"]) is not dict
            or len(update["$set"]) != 1):
        return False
    (key, value), = update["$set"].items()
    if type(value) is not int or type(key) is not str or key.count(".") != 1 or ".$[" not in key:
        return False
    names = set()
    components(key, names, set())
    return len(names) == 1 and all(n.isascii() and n.isalnum() and n[0].islower() for n in names)


def roots(doc):
    require(type(doc) is dict and doc, "nonempty array predicate")
    for field, cond in doc.items():
        require(type(field) is str, "array predicate field")
        if field in LOGIC:
            require(type(cond) is list and cond, "logical array predicate")
            for clause in cond:
                yield from roots(clause)
        else:
            yield simple(field.split(".")[0])


def tests(filters, rules, mode):
    if filters is None:
        return {}
    require(type(filters) is list and filters, "nonempty array filters")
    result = {}
    for clause in filters:
        names = set(roots(clause))
        require(len(names) == 1, "one top-level identifier per array filter")
        name, = names
        require(name.isascii() and name.isalnum() and name[0].islower() and name not in result,
                "one filter per distinct lowercase-leading ASCII identifier")
        if any(k in LOGIC for k in clause):
            rules.add("modify.filter_logic")
        if mode and mode["locale"] != "simple":
            rules.add("modify.filter_collation")
        result[name] = collation.matcher(clause, rules, mode)
    return result


def components(path, names, rules):
    parts = path.split(".")
    require(2 <= len(parts) <= 8 and simple(parts[0]) != "_id" and parts[1].startswith("$["),
            "positional component on a top-level array")
    levels = 0
    for part in parts:
        if part.startswith("$["):
            require(part.endswith("]"), "complete positional marker")
            levels += 1
            if part == "$[]":
                rules.add("modify.position")
            else:
                names.add(part[2:-1])
                rules.add("modify.filtered")
        else:
            require(not simple(part).isdecimal(), "ordinary field component")
    if levels > 1:
        rules.add("modify.nested")
    return tuple(parts)


def equality(selector):
    require(type(selector) is dict and "_id" in selector and type(selector["_id"]) is int
            and all(not simple(k).isdecimal() and type(v) is list
                    for k, v in selector.items() if k != "_id"), "array equality upsert with an integer key")


def change(update, filters, rules, mode, leaf):
    predicates = tests(filters, rules, mode)
    names = set()
    edits = []
    for op, args in update.items():
        require(op != "$rename" and type(args) is dict and args, "array modifier field map")
        for path, value in args.items():
            parts = components(path, names, rules)
            action = leaf({op: {"item": value}}, rules, {}, None)
            edits.append((parts, action))
            if op == "$unset":
                rules.add("modify.filter_unset")
            if op == "$currentDate":
                rules.add("modify.filter_date")
            if op in ("$push", "$pull", "$pullAll", "$pop", "$addToSet"):
                rules.add("modify.filter_array")
    require(edits and names == predicates.keys(), "every named placeholder needs its own predicate and vice versa")
    if len(edits) > 1:
        rules.add("modify.filter_merge")

    def apply(row, inserting=False):
        if inserting:
            rules.add("modify.filter_insert")
        result = deepcopy(row)

        def visit(current, pending):
            # Merge relative paths at each selected parent. Sibling
            # filters must all see the preimage, even if one changes
            # a field used by a second filter.
            paths = [path for path, _ in pending]
            if len(paths) != len(set(paths)):
                raise Conflict
            children = {}
            for path, action in pending:
                part = path[0]
                if part.startswith("$["):
                    require(type(current) is list, "array required at positional component")
                    name = part[2:-1]
                    for i, value in enumerate(current):
                        if not name or predicates[name]({name: value}):
                            children.setdefault(i, []).append((path[1:], action))
                else:
                    require(type(current) is dict, "ordinary path requires object")
                    children.setdefault(part, []).append((path[1:], action))
            for key, group in children.items():
                exists = type(current) is list or key in current
                if any(not path for path, _ in group):
                    if len(group) != 1:
                        raise Conflict
                    _, action = group[0]
                    after = action({"item": current[key]} if exists else {}, inserting)
                    if "item" in after:
                        current[key] = after["item"]
                    elif type(current) is list:
                        current[key] = None
                    else:
                        current.pop(key, None)
                else:
                    require(exists, "existing intermediate object or array")
                    visit(current[key], group)

        visit(result, edits)
        return result

    return apply
