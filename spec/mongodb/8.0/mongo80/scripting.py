"""Closed arithmetic examples. No evaluation of JavaScript or server input."""

from .terms import Code, Number, require

EXPRESSION = "this.v > 1"
PREDICATE = "function() { return this.v > 1; }"
ALIAS = "function() { return obj.v > 1; }"
SCALE = "function(v, factor) { return v * factor; }"
CONSTANT = "function() { return 7; }"
PAUSE = "sleep(2000) || true"
MEASURE = "function() { var t = Date.now(); sleep(40); return Date.now() - t >= 20; }"


def source(body):
    if type(body) is Code:
        require(body.scope is None, "unscoped code only")
        return body.text
    require(type(body) is str, "string or Code")
    return body


def scalar(value):
    require(type(value) is int and -1000 <= value <= 1000, "small exact integer")
    return value


def where(body, rules):
    text = source(body)
    if text in ("sleep(0) || true", MEASURE, PAUSE):
        rules.add("script.sleep")
        return lambda row: True
    require(text in (EXPRESSION, PREDICATE, ALIAS), "unknown predicate")
    rules.add("script.where")
    return lambda row: scalar(row.get("v")) > 1


def function(options, evaluate):
    require(type(options) is dict and set(options) == {"body", "lang", "args"}
            and options["lang"] == "js", "function definition")
    body = source(options["body"])
    args = evaluate(options["args"])
    require(type(args) is list, "array arguments")
    if body == CONSTANT:
        require(not args, "constant takes no arguments")
        return Number(7)
    require(body == SCALE and len(args) == 2, "expected the multiplication example")
    return Number(scalar(args[0]) * scalar(args[1]))


# Use exact integer states and a commutative monoid. No ordering, number of
# partitions or invocation of a merge on a particular server is assumed.
INIT = "function() { return {n:0, total:0}; }"
ADD = "function(s,x) { return {n:s.n+1, total:s.total+x}; }"
MERGE = "function(p,q) { return {n:p.n+q.n, total:p.total+q.total}; }"
MEAN = "function(s) { return s.total / s.n; }"
WEIGHT = "function(key,w) { return {k:key === w ? 2 : 1, total:0}; }"
WEIGH = "function(s,x) { return {k:s.k, total:s.total+s.k*x}; }"
COMBINE = "function(p,q) { return {k:p.k, total:p.total+q.total}; }"
TOTAL = "function(s) { return s.total; }"


def accumulator(options, rows, evaluate, group_key, rules):
    required = {"init", "accumulate", "accumulateArgs", "merge", "lang"}
    require(type(options) is dict and required <= set(options) <= required | {"initArgs", "finalize"}
            and options["lang"] == "js", "valid accumulator shape")
    functions = tuple(source(options[k]) for k in ("init", "accumulate", "merge"))
    finish = source(options["finalize"]) if "finalize" in options else None
    require(0 < len(rows) <= 64, "bounded nonempty group")
    numbers = []
    for row in rows:
        args = evaluate(options["accumulateArgs"], row)
        require(type(args) is list and len(args) == 1, "one argument")
        numbers.append(scalar(args[0]))
    initial = options.get("initArgs", [])
    if functions == (INIT, ADD, MERGE):
        require(initial == [] and finish in (None, MEAN), "published sum/count reduction")
        count, total = len(numbers), sum(numbers)
        if finish is None:
            return {"n": Number(count), "total": Number(total)}
        require(count & (count - 1) == 0, "exact binary means only")
        return Number(total / count)
    require(functions == (WEIGHT, WEIGH, COMBINE) and finish == TOTAL and type(initial) is list
            and len(initial) == 2 and type(initial[1]) is int, "weighted group reduction")
    key, preferred = initial
    if type(key) is str:
        require(key.startswith("$") and "." not in key, "field reference")
        if type(group_key) is not dict:
            require(key == group_key, "unrelated field for initArgs")
            rules.add("script.scalar_weight")
            # A scalar key has no named field equal to the preferred integer.
            return Number(sum(numbers))
        require(len(group_key) == 1, "single-field group key")
        field, expr = next(iter(group_key.items()))
        require(type(expr) is str and expr.startswith("$") and "." not in expr, "field-backed group key")
        if key[1:] != field:
            require(key == expr, "source or key name")
            rules.add("script.renamed_init")
            return Number(sum(numbers))
        rules.add("script.group_init")
        key = evaluate(expr, rows[0])
    weight = 2 if scalar(key) == scalar(preferred) else 1
    return Number(weight * sum(numbers))
