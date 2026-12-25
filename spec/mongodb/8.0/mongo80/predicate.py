"""Documented query predicates for simple collation over a finite BSON domain."""

from . import bitwise, bson_types, numeric_order, patterns
from .bson_types import NUMBERS
from .paths import Matches, match_paths
from .terms import BsonLimit, DBPointer, Decimal128, Long, Regex, RepeatedText, Symbol, Undefined, require
LOGIC = ("$and", "$or", "$nor")


def equals(a, b):
    if type(a) is Symbol:
        a = a.text
    if type(b) is Symbol:
        b = b.text
    if type(a) is RepeatedText and type(b) is str:
        return len(b) == a.size and b.count(a.char) == a.size
    if type(b) is RepeatedText and type(a) is str:
        return equals(b, a)
    if type(a) is BsonLimit or type(b) is BsonLimit:
        return a is b
    if type(a) in numeric_order.TYPES and type(b) in numeric_order.TYPES:
        return numeric_order.key(a) == numeric_order.key(b)
    if type(a) is not type(b):
        return False
    if type(a) is list:
        return len(a) == len(b) and all(equals(x, y) for x, y in zip(a, b))
    if type(a) is dict:
        return list(a) == list(b) and all(equals(a[k], b[k]) for k in a)
    return a == b


def path_values(value, parts):
    """Distinct values have their own leaf handling, separate from query matching."""
    if not parts:
        return [value]
    head, tail = parts[0], parts[1:]
    if type(value) is list:
        if head.isdecimal():
            index = int(head)
            return path_values(value[index], tail) if index < len(value) else []
        return [x for member in value if type(member) is dict for x in path_values(member, parts)]
    if type(value) is dict and head in value:
        return path_values(value[head], tail)
    return []


def members(values):
    if type(values) is Matches:
        return values.members
    return [item for v in values for item in (v if type(v) is list else [v])]


def validate(value):
    require((type(value) in bson_types.TYPES or type(value) is BsonLimit)
            and type(value) not in (Regex, Undefined, Symbol, DBPointer), "unsupported comparison type")
    if type(value) is int:
        require(-(2**31) <= value < 2**31, "out-of-range int32")
    if type(value) is list:
        for item in value:
            validate(item)
    if type(value) is dict:
        for key, child in value.items():
            require(not key.startswith("$"), "query expression in literal")
            validate(child)


def equal_candidate(values, arg):
    if arg is None and (values.missing if type(values) is Matches else not values):
        return True
    return any(equals(v, arg) for v in values) or any(equals(v, arg) for v in members(values))


def range_predicate(name, arg, rules):
    validate(arg)
    if arg is None:
        rules.add("query.null_range")
        return lambda vs: name in ("$gte", "$lte") and equal_candidate(vs, None)
    boundary = type(arg) is BsonLimit
    rules.add("query.boundary" if boundary else "query.order")
    right = bson_types.comparison_key(arg)

    def bound(value):
        if type(arg) in numeric_order.TYPES:
            return type(value) in numeric_order.TYPES and numeric_order.bounds(name, value, arg)
        left = bson_types.comparison_key(value)
        if not boundary and left[0] != right[0]:
            return False
        return {"$lt": left < right, "$lte": left <= right,
                "$gt": left > right, "$gte": left >= right}[name]

    # A traversable array contributes its direct members. Its entire
    # value also participates when it falls within the operand bracket.
    if boundary or type(arg) is list:
        return lambda vs: any(map(bound, vs)) or any(map(bound, members(vs)))
    return lambda vs: any(map(bound, members(vs)))


def membership(name, arg, rules):
    require(type(arg) is list, "expected operand list")
    conjunction = name == "$all"
    rules.add("query.all" if conjunction else "query.membership")
    if conjunction and arg and all(type(item) is dict and set(item) == {"$elemMatch"} for item in arg):
        rules.add("paths.all_elements")
        tests = [condition(item, rules) for item in arg]
        return lambda vs: all(test(vs) for test in tests)

    literals, searches = [], []
    for item in arg:
        if type(item) is Regex:
            rules.add("paths.regex_all" if conjunction else "query.regex_in")
            searches.append(patterns.query(item, "", rules))
        else:
            validate(item)
            if item is None:
                rules.add("query.null")
            literals.append(item)

    def matches(vs):
        if conjunction:
            return (bool(arg) and all(equal_candidate(vs, x) for x in literals)
                    and all(any(test(v) for v in members(vs)) for test in searches))
        found = (any(equal_candidate(vs, x) for x in literals)
                 or any(test(v) for test in searches for v in members(vs)))
        return found == (name == "$in")

    return matches


def operator(name, arg, rules, options):
    if name in bitwise.TESTS:
        return bitwise.test(name, arg, rules)
    if name in ("$eq", "$ne"):
        if type(arg) is not RepeatedText:
            validate(arg)
        rules.add("query." + name[1:])
        if arg is None:
            rules.add("query.null")
        return lambda vs: equal_candidate(vs, arg) == (name == "$eq")
    if name in ("$lt", "$lte", "$gt", "$gte"):
        return range_predicate(name, arg, rules)
    if name in ("$in", "$nin", "$all"):
        return membership(name, arg, rules)
    if name == "$exists":
        require(type(arg) is bool, "boolean existence predicate")
        rules.add("query.exists")
        return lambda vs: bool(vs) == arg
    if name == "$type":
        selectors = arg if type(arg) is list else [arg]
        require(selectors, "empty type selector")
        aliases = [bson_types.selector(item) for item in selectors]
        if any(type(item) is int for item in selectors):
            rules.add("query.type_code")
        rules.add("query.type")
        return lambda vs: any(bson_types.name(v) in aliases or
                              ("number" in aliases and type(v) in (*NUMBERS, Decimal128))
                              for v in vs + members(vs))
    if name == "$not":
        if type(arg) is Regex:
            rules.add("query.logic")
            rules.add("paths.regex_not")
            matches = patterns.query(arg, "", rules)
            return lambda vs: not any(matches(v) for v in members(vs))
        require(type(arg) is dict and arg and all(k.startswith("$") for k in arg),
                "operator expression required")
        rules.add("query.logic")
        inner = condition(arg, rules)
        return lambda vs: not inner(vs)
    if name == "$size":
        require(type(arg) is int and arg >= 0, "expected integer array size")
        rules.add("query.size")
        return lambda vs: any(type(v) is list and len(v) == arg for v in vs)
    if name == "$elemMatch":
        require(type(arg) is dict and arg, "element predicate required")
        rules.add("query.element")
        if all(k.startswith("$") and k not in LOGIC for k in arg):
            inner = condition(arg, rules)
            return lambda vs: any(inner(Matches.element(v)) for seq in vs if type(seq) is list for v in seq)
        inner_rules = set()
        inner = predicate(arg, inner_rules)
        require("script.where" not in inner_rules, "top-level script predicate")
        rules.update(inner_rules)
        def elements(vs):
            for seq in vs:
                if type(seq) is not list:
                    continue
                for member in seq:
                    if type(member) is list:
                        member = {str(i): item for i, item in enumerate(member)}
                    if type(member) is dict and inner(member):
                        return True
            return False

        return elements
    if name == "$mod":
        require(type(arg) is list and len(arg) == 2 and all(type(v) is int for v in arg)
                and arg[0] > 0, "positive integral divisor required")
        rules.add("query.mod")
        return lambda vs: any(type(v) in (int, Long) and
                              (abs(v) % arg[0]) * (-1 if v < 0 else 1) == arg[1]
                              for v in members(vs))
    if name == "$regex":
        matches = patterns.query(arg, options, rules)
        return lambda vs: any(matches(v) for v in members(vs))
    require(False, f"unsupported predicate {name}")


def condition(spec, rules):
    if type(spec) is Regex:
        return operator("$regex", spec, rules, "")
    if type(spec) is not dict or not any(k.startswith("$") for k in spec):
        return operator("$eq", spec, rules, "")
    require("$options" not in spec or "$regex" in spec, "$options requires $regex")
    predicates = [operator(k, v, rules, spec.get("$options", ""))
                  for k, v in spec.items() if k != "$options"]
    return lambda values: all(test(values) for test in predicates)


def clause(key, value, rules, expression):
    if key == "$expr":
        require(expression is not None, "$expr outside a permitted top-level predicate")
        return expression(value)
    if key == "$where":
        from .scripting import where
        return where(value, rules)
    if type(value) is dict and ("$geoWithin" in value or "$geoIntersects" in value):
        from .geo import clause as geo_clause
        return geo_clause(key, value, rules)
    if key == "$jsonSchema":
        from .schema import compile_schema
        return compile_schema(value, rules)
    if key in LOGIC:
        require(type(value) is list and value, "expected nonempty logical clauses")
        rules.add("query.logic")
        tests = [predicate(sub, rules, expression=expression) for sub in value]
        if key == "$and":
            return lambda row: all(p(row) for p in tests)
        return lambda row: any(p(row) for p in tests) == (key == "$or")
    parts = key.split(".")
    require(all(p and not p.startswith("$") and "\0" not in p for p in parts), "invalid query path")
    if len(parts) > 1:
        rules.add("query.path")
    test = condition(value, rules)
    return lambda row: test(match_paths(row, parts))


def predicate(query, rules, *, expression=None):
    # Only logical clauses inherit a top-level expression environment.
    # Element predicates and array filters compile without it.
    require(type(query) is dict, "expected a query document")
    clauses = [clause(k, v, rules, expression) for k, v in query.items()]
    return lambda row: all(test(row) for test in clauses)
