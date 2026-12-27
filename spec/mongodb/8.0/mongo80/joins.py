"""Finite, read-only joins of quiescent sources in a single database."""

from copy import deepcopy

from .expressions import bindings, value
from .paths import match_paths
from .predicate import equal_candidate
from .query import fields, simple
from .terms import Bag, Undefined, require


def parse(name, arg):
    if name == "$lookup":
        fields(arg, ["as"], ["from", "localField", "foreignField", "pipeline", "let"])
        simple(arg["as"])
        require(("localField" in arg) == ("foreignField" in arg), "paired equality keys")
        if "localField" in arg:
            for key in ("localField", "foreignField"):
                require(type(arg[key]) is str, "lookup equality path")
                for part in arg[key].split("."):
                    simple(part)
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
    left = spec["localField"].split(".")
    right = spec["foreignField"].split(".")
    if len(left) > 1 or len(right) > 1:
        rules.add("lookup.paths")
    found = match_paths(local, left)
    # The local side contributes terminal elements. An empty set of
    # keys becomes one null, even when the last array was empty.
    values = found.members or [None]
    require(all(type(v) is not Undefined for v in values), "undefined local join depends on the engine")
    if any(type(v) is list for v in found):
        rules.add("lookup.array")
    if not found.members:
        rules.add("lookup.null")
    if any(part.isdecimal() for part in right):
        require(all(v is not None for v in values), "numeric foreign null join depends on the index")

    def selected(row):
        # A foreign terminal array supplies its complete value as well
        # as individual elements. A missing branch can still match null
        # alongside sibling values. Visit each document only once.
        candidates = match_paths(row, right)
        if candidates.missing:
            rules.add("lookup.null")
        if any(type(v) is list for v in candidates):
            rules.add("lookup.foreign_array")
        if any(type(v) is Undefined for v in candidates.members) and any(v is None for v in values):
            rules.add("lookup.undefined")
        return any(equal_candidate(candidates, v) for v in values)

    return [row for row in foreign if selected(row)]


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
