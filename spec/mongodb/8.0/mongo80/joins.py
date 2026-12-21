"""Finite, read-only joins of quiescent sources in a single database."""

from copy import deepcopy

from .expressions import bindings, value
from .predicate import equals
from .query import fields, simple
from .terms import Bag, Undefined, require


def parse(name, arg):
    if name == "$lookup":
        fields(arg, ["as"], ["from", "localField", "foreignField", "pipeline", "let"])
        simple(arg["as"])
        require(("localField" in arg) == ("foreignField" in arg), "paired equality keys")
        if "localField" in arg:
            simple(arg["localField"])
            simple(arg["foreignField"])
        else:
            require("pipeline" in arg, "lookup predicate or pipeline")
        if "let" in arg:
            require(type(arg["let"]) is dict and "pipeline" in arg, "lookup let scope")
        namespace = "from"
    else:
        require(name == "$unionWith", "join stage")
        if type(arg) is str:
            arg = {"coll": arg}
        fields(arg, [], ["coll", "pipeline"])
        namespace = "coll"
    if namespace in arg:
        simple(arg[namespace])
    stages = arg.get("pipeline", [])
    require(type(stages) is list and all(type(s) is dict and len(s) == 1 for s in stages),
            "foreign pipeline")
    return arg, arg.get(namespace), stages


def violation(stages):
    """Source selection in 8.0 is a static property, even on empty inputs."""
    require(type(stages) is list, "pipeline array")
    for stage in stages:
        require(type(stage) is dict and len(stage) == 1, "one stage per document")
        name, arg = next(iter(stage.items()))
        if name == "$documents":
            return "documents.position"
        if name not in ("$lookup", "$unionWith"):
            continue
        _, source, branch = parse(name, arg)
        inline = bool(branch and "$documents" in branch[0])
        if (source is not None) == inline:
            return "join.namespace"
        if any("$merge" in item or "$out" in item for item in branch):
            return "join.no_output"
        if issue := violation(branch[1:] if inline else branch):
            return issue
    return None


def inline_rows(expr, scope, rules):
    result = value(expr, None, rules, scope)
    require(type(result) is list and all(type(doc) is dict for doc in result), "inline documents")
    rules.add("stage.documents")
    return deepcopy(result)


def match(local, foreign, spec, rules):
    key = spec["localField"]
    other = spec["foreignField"]
    scalar = (str, int, type(None))
    if key not in local or any(other not in document for document in foreign):
        rules.add("lookup.null")
    values = local.get(key)
    if type(values) is list:
        rules.add("lookup.array")
        require(values, "nonempty local arrays")
    else:
        values = [values]
    if any(type(row.get(other)) is Undefined for row in foreign):
        require(values == [None], "undefined foreign value and a null or missing local field")
        rules.add("lookup.undefined")
    require(all(type(v) in scalar for v in values)
            and all(type(row.get(other)) in (*scalar, Undefined) for row in foreign), "simple equality inputs")
    return [row for row in foreign if any(equals(v, row.get(other)) for v in values)]


def expand(name, arg, rows, rules, scope, sources, pipeline):
    spec, source, stages = parse(name, arg)
    if source is not None:
        require(type(sources) is dict and source in sources, "known foreign collection")
        require(type(sources[source]) is list and all(type(d) is dict for d in sources[source]),
                "foreign source documents")
    else:
        require(stages and "$documents" in stages[0], "inline document source")

    def branch(local):
        environment = scope
        if "let" in spec:
            rules.add("lookup.bindings")
            environment = bindings(spec["let"], local, rules, scope)
        if source is None:
            start = inline_rows(stages[0]["$documents"], environment, rules)
            rest = stages[1:]
        else:
            start, rest = deepcopy(sources[source]), stages
        if "localField" in spec:
            rules.add("lookup.equality")
            start = match(local, start, spec, rules)
            if rest:
                rules.add("lookup.concise")
        return pipeline(start, rest, rules, scope=environment, sources=sources)

    if name == "$unionWith":
        other = branch(None)
        return rows + (other.members if type(other) is Bag else other)
    return [{**row, spec["as"]: branch(row)} for row in rows]
