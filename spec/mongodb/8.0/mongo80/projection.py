"""Find and findAndModify projections, including array operators and computed paths."""

from . import collated_values, collation, project_paths, query
from .predicate import condition, predicate
from .terms import LastField, OneOf, require


def flag(value):
    return type(value) is bool or type(value) is int and -(2**31) <= value < 2**31


def violation(spec):
    require(type(spec) is dict and spec and all(type(k) is str for k in spec), "named projection fields")
    paths = [path.split(".") for path in spec]
    if "" in spec:
        return "projection.empty"
    if any("$" in path[:-1] for path in paths):
        return "projection.terminal"
    if sum(path[-1] == "$" for path in paths) > 1:
        return "projection.unique"
    for path, expr in spec.items():
        if type(expr) is dict and "$slice" in expr:
            if path.endswith(".$"):
                return "projection.combine"
            if any(key.startswith(path + ".") for key in spec):
                return "projection.collision"
            operand = expr["$slice"]
            if (type(operand) is list and len(operand) == 2 and all(type(i) is int for i in operand)
                    and operand[1] <= 0):
                return "projection.take"
        if type(expr) is dict and type(expr.get("$elemMatch")) is dict and "$text" in expr["$elemMatch"]:
            return "projection.text"
    if any(key.startswith(prefix + ".") and not project_paths.nested(spec[prefix])
           for key in spec for prefix in spec):
        return "projection.parent"
    if len({bool(v) for k, v in spec.items() if k != "_id" and flag(v)}) > 1:
        return "projection.mix"
    return None


def slice_window(arg, rules):
    if type(arg) is int:
        require(-(2**31) < arg < 2**31 and arg != 0, "nonzero int32 extent")
        rules.add("projection.edges")
        return slice(None, arg) if arg > 0 else slice(arg, None)
    require(type(arg) is list and len(arg) == 2 and all(type(v) is int and -(2**31) < v < 2**31 for v in arg)
            and arg[1] > 0, "signed skip and positive take")
    rules.add("projection.window")
    return tuple(arg)


def sliced(row, path, window, include):
    source = row[path[0]]
    values = source if len(path) == 1 else source[path[1]]
    require(type(values) is list, "existing array for slice")
    if type(window) is slice:
        items = values[window]
    else:
        skip, take = window
        start = skip if skip >= 0 else max(0, len(values) + skip)
        items = values[start:start + take]
    if len(path) == 1:
        return items
    return {**({} if include else source), path[1]: items}


def positional(selector, target, rules):
    require(type(selector) is dict and len(selector) == 1, "one array predicate for positional projection")
    key, spec = next(iter(selector.items()))
    parts = [query.simple(k) for k in key.split(".")]
    require(len(parts) <= 2, "direct array or one member field")
    if type(spec) is dict:
        require(len(spec) == 1 and next(iter(spec)) in ("$eq", "$gt", "$gte", "$lte", "$lt", "$elemMatch"),
                "unambiguous element condition")
    else:
        query.literal(spec)
    field = parts[0]
    rules.add("projection.position")
    if field != target:
        rules.add("projection.parallel")
    matches = predicate(selector, rules)

    def choose(row):
        require(type(row.get(field)) is list and type(row.get(target)) is list
                and len(row[field]) == len(row[target]), "equal length arrays")
        for index, element in enumerate(row[field]):
            if matches({field: [element]}):
                return [row[target][index]]
        require(False, "position unavailable")

    return choose


def element(spec, rules):
    require(type(spec) is dict and spec, "explicit element condition")
    rules.add("projection.element")
    if all(k.startswith("$") for k in spec):
        matches = condition(spec, rules)
        return lambda item: matches([item])
    matches = predicate(spec, rules)
    return lambda item: type(item) is dict and matches(item)


def collated_sort(rows, spec, rules, mode):
    """The two English equivalence classes have unspecified internal order."""
    require(mode == {"locale": "en_US", "strength": 2}, "documented English array sort")
    source = {"$sortArray": {"input": "$array", "sortBy": {"str": 1}}}
    require(spec.get("sortedArray") == source, "direct array projection")
    keep = {k: v for k, v in spec.items() if k != "sortedArray"}
    require(keep in ({}, {"_id": 1, "str": 1}), "documented sibling fields")
    rules.add("collation.array_sort")
    out = []
    for row in rows:
        base = {"_id": row["_id"], **({"str": row["str"]} if keep else {})}
        items = row.get("array")
        if items is None:
            out.append({**base, "sortedArray": None})
            continue
        require(type(items) is list and len(items) == 4 and
                all(type(v) is dict and set(v) == {"str"} and type(v["str"]) is str for v in items)
                and {v["str"] for v in items} == {"a", "A", "b", "B"}, "two pairs of equivalent words")
        first, last = ([v for v in items if collation.equivalent(v["str"], key, mode)]
                       for key in ("a", "b"))
        out.append(OneOf(tuple({**base, "sortedArray": left + right}
                               for left in (first, first[::-1]) for right in (last, last[::-1]))))
    return out


def apply(rows, spec, selector, rules, mode=None, *, scope=None):
    """Return None for a required command failure, never for an unmodeled input."""
    if reason := violation(spec):
        rules.add(reason)
        if reason != "projection.parent":
            return None
    if not any(k.endswith(".$") or type(v) is dict and v.keys() & {"$slice", "$elemMatch"}
               for k, v in spec.items()):
        if not all(flag(v) for v in spec.values()) or any("." in k for k in spec):
            effective = mode if mode and mode["locale"] != "simple" else None
            if effective and type(spec.get("sortedArray")) is dict and "$sortArray" in spec["sortedArray"]:
                require(not scope, "no variables on array sort")
                return collated_sort(rows, spec, rules, effective)
            if effective:
                require(not scope and collated_values.supported(spec), "collated projection")
            return project_paths.render(rows, spec, rules, {} if scope is None else scope, "find",
                                        mode=effective)
    ordinary = {query.simple(k): int(bool(v)) for k, v in spec.items() if flag(v) and not k.endswith(".$")}
    if any(flag(v) and (type(v) is bool or v not in (0, 1)) for v in spec.values()):
        rules.add("projection.flags")
    extra = spec.keys() - ordinary.keys()
    if not extra:
        return query.project(rows, ordinary, rules)
    require(len(extra) == 1 and (not mode or next(iter(extra)).endswith(".$")),
            "one array projection with simple comparison or collated position")
    key, = extra
    expr = spec[key]
    is_positional = key.endswith(".$")
    path = [query.simple(k) for k in key.removesuffix(".$").split(".")]
    field = path[0]
    require(field != "_id" and field not in ordinary, "disjoint ordinary and array paths")
    rules.add("query.project")
    if not is_positional and type(expr) is dict and "$slice" in expr:
        query.fields(expr, ["$slice"])
        require(len(path) <= 2 and all(field in row and (len(path) == 1 or
                type(row[field]) is dict and path[1] in row[field]) for row in rows), "present slice path")
        window = slice_window(expr["$slice"], rules)
        include = any(v for k, v in ordinary.items() if k != "_id")
        require(include or ordinary.get("_id") != 1, "unspecified id-only inclusion with slice")
        if len(path) == 2:
            rules.add("projection.embedded")
        base = query.project(rows, ordinary, rules) if ordinary else rows
        return [{**out, field: sliced(row, path, window, include)}
                for out, row in zip(base, rows, strict=True)]

    require(len(path) == 1 and all(v or k == "_id" for k, v in ordinary.items()), "inclusion with array")
    if is_positional:
        require(flag(expr) and expr, "positional inclusion")
        if mode:
            require(field in selector and not scope, "one collated position from the matched array")
            matches = collation.element_match(selector[field], mode, rules)
            rules.add("collation.array_position")

            def choose(row):
                selected = [item for item in row[field] if matches(item)]
                require(selected, "collated match required")
                return selected[:1]
        else:
            choose = positional(selector, field, rules)
    else:
        query.fields(expr, ["$elemMatch"])
        matches = element(expr["$elemMatch"], rules)
        rules.add("projection.order")

    results = []
    for row in rows:
        base = {k: v for k, v in row.items() if ordinary.get(k, k == "_id")}
        if is_positional:
            results.append({**base, field: choose(row)})
        else:
            require(type(row.get(field)) is list, "present array for element projection")
            for value in row[field]:
                if matches(value):
                    results.append(LastField({**base, field: [value]}, field))
                    break
            else:
                results.append(base)
    return results
