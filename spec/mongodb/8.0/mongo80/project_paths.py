"""Projection paths select fields at every array depth. No array indices are consumed."""

from dataclasses import dataclass, field

from .expressions import ExpressionFailure, MISSING, value
from .query import simple
from .terms import require


# Root operators exercised in find's expression position. The projection
# operators, $meta and match-only syntax have other entry points.
COMPUTED = frozenset({
    "$abs", "$acos", "$acosh", "$add", "$allElementsTrue", "$and", "$anyElementTrue", "$arrayElemAt",
    "$arrayToObject", "$asin", "$asinh", "$atan", "$atan2", "$atanh", "$avg", "$binarySize", "$bitAnd",
    "$bitNot", "$bitOr", "$bitXor", "$bsonSize", "$ceil", "$cmp", "$concat", "$concatArrays", "$cond",
    "$convert", "$cos", "$cosh", "$dateAdd", "$dateDiff", "$dateFromParts", "$dateFromString",
    "$dateSubtract", "$dateToParts", "$dateToString", "$dateTrunc", "$dayOfMonth", "$dayOfWeek",
    "$dayOfYear", "$degreesToRadians", "$divide", "$eq", "$exp", "$filter", "$first", "$firstN",
    "$floor", "$function", "$getField", "$gt", "$gte", "$hour", "$ifNull", "$in", "$indexOfArray",
    "$indexOfBytes", "$indexOfCP", "$isArray", "$isNumber", "$isoDayOfWeek", "$isoWeek", "$isoWeekYear",
    "$last", "$lastN", "$let", "$literal", "$ln", "$log", "$log10", "$lt", "$lte", "$ltrim", "$map",
    "$max", "$maxN", "$median", "$mergeObjects", "$millisecond", "$min", "$minN", "$minute", "$mod",
    "$month", "$multiply", "$ne", "$not", "$objectToArray", "$or", "$percentile", "$pow",
    "$radiansToDegrees", "$rand", "$range", "$reduce", "$regexFind", "$regexFindAll", "$regexMatch",
    "$replaceAll", "$replaceOne", "$reverseArray", "$round", "$rtrim", "$second", "$setDifference",
    "$setEquals", "$setField", "$setIntersection", "$setIsSubset", "$setUnion", "$sin", "$sinh",
    "$size", "$sortArray", "$split", "$sqrt", "$stdDevPop", "$stdDevSamp", "$strLenBytes", "$strLenCP",
    "$strcasecmp", "$substr", "$substrBytes", "$substrCP", "$subtract", "$sum", "$switch", "$tan",
    "$tanh", "$toBool", "$toDate", "$toDecimal", "$toDouble", "$toHashedIndexKey", "$toInt", "$toLong",
    "$toLower", "$toObjectId", "$toString", "$toUUID", "$toUpper", "$trim", "$trunc", "$tsIncrement",
    "$tsSecond", "$type", "$unsetField", "$week", "$year", "$zip",
})


def nested(expr):
    return type(expr) is dict and bool(expr) and all(type(k) is str and not k.startswith("$") for k in expr)


@dataclass
class Branch:
    children: dict = field(default_factory=dict)
    compute: bool = False


@dataclass(frozen=True)
class Leaf:
    retain: bool | None
    expr: object


def leaves(spec, prefix=()):
    for name, expr in spec.items():
        require(type(name) is str, "string projection name")
        parts = tuple(simple(k) for k in name.split("."))
        require(not prefix or len(parts) == 1, "dotted keys only at the root")
        path = prefix + parts
        if nested(expr):
            yield from leaves(expr, path)
        else:
            yield path, expr


def compile_spec(spec, rules, operation):
    """Resolve path conflicts and include/exclude mode before examining input rows."""
    root = Branch()
    modes = set()
    dotted = False
    adding = operation in ("$set", "$addFields")
    for path, expr in leaves(spec):
        dotted |= len(path) > 1
        if any(part.isascii() and part.isdecimal() for part in path[1:]):
            rules.add("project.numeric")
        retain = None
        if not adding and type(expr) in (bool, int):
            require(-(2**31) <= expr < 2**31, "int32 projection flag")
            retain = bool(expr)
            if operation == "find" and (type(expr) is bool or expr not in (0, 1)):
                rules.add("projection.flags")
        elif not adding:
            require(expr != {} and type(expr) is not float, "explicit literal expression")
            if operation == "find":
                require(type(expr) in (str, list) or
                        type(expr) is dict and len(expr) == 1 and next(iter(expr)) in COMPUTED,
                        "supported expression in a computed find projection")
        if not adding and (path != ("_id",) or retain is None):
            modes.add(retain is not False)
        node = root
        for name in path[:-1]:
            node.compute |= retain is None
            node = node.children.setdefault(name, Branch())
            if type(node) is Leaf:
                require(not adding, "overlapping assignments")
                raise ExpressionFailure("project.descendant", 31249)
        if path[-1] in node.children:
            require(not adding, "overlapping assignments")
            raise ExpressionFailure("project.overlap", 31250)
        node.compute |= retain is None
        node.children[path[-1]] = Leaf(retain, expr)

    require(len(modes) <= 1, "combined inclusion and exclusion")
    if not adding and any(nested(expr) for expr in spec.values()):
        rules.add("project.forms")
    if adding:
        include = False
    elif modes:
        include, = modes
    else:
        include = root.children["_id"].retain
    if include:
        root.children.setdefault("_id", Leaf(True, 1))
    if operation == "$unset":
        if dotted:
            rules.add("project.unset")
    elif adding:
        if dotted:
            rules.add("project.assign")
    elif root.compute:
        rules.add("project.value" if operation == "find" else "stage.computed")
        if dotted:
            rules.add("project.construct")
    else:
        rules.add("query.project")
        if dotted:
            rules.add("project.keep" if include else "project.drop")
    return root, include


def render(rows, spec, rules, scope, operation, *, mode=None):
    require(type(spec) is dict and spec, "nonempty field selection")
    tree, include = compile_spec(spec, rules, operation)

    def apply(node, current, source):
        if type(node) is Leaf:
            if node.retain is None:
                return value(node.expr, source, rules, scope, mode=mode)
            return current if node.retain else MISSING
        if type(current) is list:
            return [out for item in current if (out := apply(node, item, source)) is not MISSING]
        if type(current) is not dict:
            if not node.compute:
                return MISSING if include else current
            current = {}
        # Keep stored fields in input order. Add new computed fields in specification
        # order, evaluating every expression against the unchanged input document.
        result = {}
        for key, item in current.items():
            if key in node.children:
                item = apply(node.children[key], item, source)
            elif include:
                continue
            if item is not MISSING:
                result[key] = item
        for key, child in node.children.items():
            if key not in current and (item := apply(child, MISSING, source)) is not MISSING:
                result[key] = item
        return result

    return [apply(tree, row, row) for row in rows]
