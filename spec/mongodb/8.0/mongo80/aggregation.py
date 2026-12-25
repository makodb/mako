"""Pipeline composition with explicit order and cardinality constraints."""

from copy import deepcopy

from . import buckets, collation, fulltext, gaps, geo_near, graph, joins, redaction, sampling, text_transform, windows
from .accumulators import group
from . import collated_values, fusion, project_paths
from .expressions import MISSING, bindings, path, selector
from .query import fields, nat, order, simple
from .reshape import transform
from .terms import Bag, CarryRows, Long, require, same_pattern


def options(opts):
    require(not set(opts) - {"hint", "maxTimeMS", "comment", "allowDiskUse", "batchSize", "let", "collation"},
            "unmodeled aggregate option")
    require(type(opts.get("allowDiskUse", False)) is bool, "boolean disk use")
    require(nat(opts.get("maxTimeMS", 0)) == 0, "no finite time limits in this profile")
    require(opts.get("hint", "_id_") in ("_id_", {"_id": 1}), "only the primary index")
    if "batchSize" in opts:
        require(nat(opts["batchSize"]) > 0, "positive client batch size")
    if "let" in opts:
        require(type(opts["let"]) is dict, "command let requires a document")


def unwind(rows, arg, rules):
    from .paths import extract
    options = {"path": arg} if type(arg) is str else arg
    fields(options, ["path"], ["preserveNullAndEmptyArrays", "includeArrayIndex"])
    key = options["path"]
    require(type(key) is str and key.startswith("$"), "unwind field path")
    parts = [simple(k) for k in key[1:].split(".")]
    preserve = options.get("preserveNullAndEmptyArrays", False)
    require(type(preserve) is bool, "boolean preserve option")
    if preserve:
        rules.add("unwind.preserve")
    index = None
    if "includeArrayIndex" in options:
        index = simple(options["includeArrayIndex"])
        require(index != parts[0] and all(index not in r for r in rows), "new top-level index field")
        rules.add("unwind.index")
    result = []
    for row in rows:
        field = extract(row, parts, MISSING, traverse=False)
        array = type(field) is list
        if field is MISSING or field is None or array and not field:
            if not preserve:
                continue
            values = [MISSING if array else field]
        else:
            if not array:
                rules.add("unwind.scalar")
            values = field if array else [field]
        for i, item in enumerate(values):
            new = deepcopy(row)
            if array:
                owner = path(new, parts[:-1])
                if item is MISSING:
                    del owner[parts[-1]]
                else:
                    owner[parts[-1]] = deepcopy(item)
            if index:
                new[index] = Long(i) if array and field else None
            result.append(new)
    return result


def prohibited_facet(stages):
    require(type(stages) is list, "pipeline array")
    for stage in stages:
        if type(stage) is dict and list(stage) == ["$facet"]:
            branches = stage["$facet"]
            require(type(branches) is dict and branches, "named facet branches")
            for name, pipeline in branches.items():
                simple(name)
                require(type(pipeline) is list, "facet branch array")
                for entry in pipeline:
                    require(type(entry) is dict and len(entry) == 1, "one facet stage")
                    if next(iter(entry)) in ("$facet", "$out", "$merge", "$collStats", "$indexStats"):
                        return True
    return False


def database(stages, rules, let=None):
    require(type(stages) is list and stages and type(stages[0]) is dict
            and list(stages[0]) == ["$documents"], "inline database source")
    scope = {}
    if let is not None:
        rules.add("aggregate.let")
        scope = bindings(let, None, rules, {})
    rows = joins.inline_rows(stages[0]["$documents"], scope, rules)
    return pipeline(rows, stages[1:], rules, scope=scope)


def pipeline(rows, stages, rules, let=None, mode=None, *, scope=None, ordered=False, sources=None, indexes=None):
    require(type(stages) is list, "pipeline must be an array")
    require(not prohibited_facet(stages), "prohibited facet branch")
    require(not joins.violation(stages), "unsupported source or subpipeline")
    if stages and type(stages[0]) is dict and "$rankFusion" in stages[0]:
        require(not (mode or let or scope), "simple local fusion")
        return fusion.apply(rows, stages, rules, pipeline)
    if geo_near.has_stage(stages):
        require(not (mode or let or scope), "simple proximity pipeline")
        rows = geo_near.pipeline(rows, indexes, stages, rules)
        require(all(type(s) is dict and set(s) <= {"$limit", "$skip"} for s in stages[1:]),
                "only skip or limit after proximity")
        ordered = True
        stages = stages[1:]
    if fulltext.applies(stages):
        require(not (mode or let or scope), "simple text pipeline")
        return fulltext.pipeline(rows, indexes, stages, rules)
    scope = {} if scope is None else scope
    if let is not None:
        rules.add("aggregate.let")
        effective = mode if mode and mode["locale"] != "simple" else None
        if effective:
            require(collated_values.supported(let), "collated let expressions")
        scope = bindings(let, None, rules, {}, mode=effective)
    for position, stage in enumerate(stages):
        require(type(stage) is dict and len(stage) == 1, "one stage per document")
        name, arg = next(iter(stage.items()))
        projected = mode and name == "$project" and not text_transform.literal_projection(arg)
        if projected:
            require(position + 1 == len(stages) and collated_values.supported(arg),
                    "terminal collated projection")
        elif mode:
            require(name in ("$match", "$sort", "$count") and not (type(arg) is dict and "$expr" in arg)
                    or name == "$project" and text_transform.literal_projection(arg),
                    "collated pipeline profile")
        if name == "$sample" or name == "$match" and type(arg) is dict and "$sampleRate" in arg:
            if (name == "$sample" and position + 2 == len(stages)
                    and same_pattern(stages[-1], {"$match": {"a": {"$gte": 0}}})):
                # The post-draw filter in the published cursor plan tests
                # must accept every eligible input, independently of the draw.
                sample = sampling.choose(name, arg, rows, rules)
                match = collation.matcher(stages[-1]["$match"], rules, mode)
                require(all(match(row) for row in sample.population), "identity match on sampled rows")
                rules.update(("stage.match", "sample.retained"))
                return sample
            require(position + 1 == len(stages) or name == "$sample" and
                    all(type(s) is dict and set(s) == {"$sample"} for s in stages[position + 1:]),
                    "sample draws must be terminal")
            rows = sampling.choose(name, arg, rows, rules)
            if position + 1 == len(stages):
                return rows
            continue
        if name == "$match":
            match = collation.matcher(arg, rules, mode, expression=selector(rules, "stage.expression", scope))
            rows = [row for row in rows if match(row)]
        elif name == "$sort":
            rows = order(rows, arg, rules, mode, allow_unique=True)
            ordered = True
        elif projected and mode["locale"] != "simple":
            rows = project_paths.render(rows, arg, rules, scope, name, mode=mode)
        elif name in ("$project", "$unset", "$set", "$addFields", "$replaceWith", "$replaceRoot"):
            rows = transform(rows, name, arg, rules, scope)
        elif name == "$unwind":
            rows = unwind(rows, arg, rules)
            ordered = False
        elif name == "$facet":
            rows = [{label: pipeline(deepcopy(rows), branch, rules, scope=scope, ordered=ordered, sources=sources)
                     for label, branch in arg.items()}]
            ordered = False
        elif name in ("$lookup", "$unionWith"):
            rows = joins.expand(name, arg, rows, rules, scope, sources, pipeline)
            ordered = False
        elif name == "$graphLookup":
            rows = graph.expand(arg, rows, rules, scope, sources)
            ordered = False
        elif name == "$redact":
            rows = redaction.apply(rows, arg, rules, scope)
        elif name in ("$fill", "$densify"):
            if name == "$fill":
                rows = gaps.fill(rows, arg, rules, scope, ordered=ordered)
                if type(rows) is CarryRows:
                    require(position + 1 == len(stages), "unordered carry must be terminal")
                    rules.add("stage.fill")
                    return rows
            else:
                rows = gaps.densify(rows, arg, rules, scope)
            ordered = False
        elif name == "$setWindowFields":
            rows = windows.apply(rows, arg, rules, scope)
            ordered = False
        elif name in ("$bucket", "$bucketAuto"):
            # Preferred endpoints can be value predicates. They must never
            # enter another expression as if they were concrete BSON values.
            require(name != "$bucketAuto" or position + 1 == len(stages)
                    or stages[position + 1] == {"$unset": "_id"}, "automatic bounds are terminal predicates")
            rows = buckets.separate(name, rows, arg, ordered, rules, scope)
            ordered = False
        elif name == "$group":
            rows = group(rows, arg, ordered, rules, scope)
            ordered = False
        elif name == "$count":
            simple(arg)
            rows = [{arg: len(rows)}] if rows else []
        elif name == "$sortByCount":
            rows = group(rows, {"_id": arg, "count": {"$sum": 1}}, ordered, rules, scope)
            require(len({r["count"] for r in rows}) == len(rows), "frequency ties")
            rows.sort(key=lambda row: -row["count"])
            ordered = True
        elif name in ("$skip", "$limit"):
            require(ordered or len(rows) <= 1, "unordered window")
            valid = type(arg) is int and 0 <= arg < 2**31 or type(arg) is Long and 0 <= arg < 2**63
            require(valid and (name == "$skip" or arg > 0), "signed count in the stage domain")
            if arg == 0:
                rules.add("limits.zero_skip")
            if type(arg) is Long and arg > 0:
                rules.add("limits.stage_range")
            rows = rows[arg:] if name == "$skip" else rows[:arg]
        else:
            require(False, f"unmodeled pipeline stage {name}")
        rules.add("stage." + name[1:].lower())
    return rows if ordered or len(rows) <= 1 else Bag(rows)
