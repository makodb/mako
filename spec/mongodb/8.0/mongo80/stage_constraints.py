"""Source-backed pipeline argument failures with successful neighboring stages."""

from dataclasses import replace

from .geo_cases import index
from .geo_near_cases import plane
from .operator_trials import Rejection, Subject, aggregate, calculated_failure, failure, population, reject
from .output import Output
from .terms import Long, SourceReview, fail, require


ROW = {"_id": 1, "v": 2, "x": [2, 3], "obj": {"_id": 1, "a": 4}}


def transformation():
    for name in ("$addFields", "$set"):
        yield name, "string", {"b": "$v"}, "b", "limits.stage_fields", 40272 if name == "$addFields" else None
    for label, bad in (("scalar", 5), ("empty", {}), ("mix", {"v": 1, "x": 0})):
        yield "$project", label, {"v": 1}, bad, "limits.stage_project", None
    for label, arg, code in (("numeric", 1, 31002), ("empty", [], 31119), ("mixed", ["x", 1, "v"], 31120)):
        yield "$unset", label, ["x", "v"], arg, "limits.stage_unset", code
    root = {"newRoot": "$obj"}
    for label, arg, code in (("scalar", 1, 40229), ("extra", {**root, "path": 2}, 40415),
                             ("missing", {}, 40414)):
        yield "$replaceRoot", label, root, arg, "limits.stage_root", code
    for label, field in (("type", "$v"), ("absent", "$absent")):
        yield "$replaceRoot", label, root, {"newRoot": field}, "limits.root_value", 40228
        yield "$replaceWith", label, "$obj", field, "limits.root_value", None
    for label, arg, code in (("scalar", 1, 15981), ("absent", {}, 28812), ("number", {"path": 2}, 28808),
                             ("short", "x", 28818), ("prefix", {"path": "x"}, 28818),
                             ("preserve", {"path": "$x", "preserveNullAndEmptyArrays": 2}, 28809),
                             ("extra", {"path": "$x", "unknown": 3}, 28811)):
        yield "$unwind", label, {"path": "$x"}, arg, "limits.stage_unwind", code
    for label, arg, code in (("empty", "", 28810), ("type", 2, 28810), ("path", "$path", 28822)):
        valid = {"path": "$x", "includeArrayIndex": "position"}
        yield "$unwind", "index_" + label, valid, {**valid, "includeArrayIndex": arg}, "limits.stage_unwind", code
    for label, invalid in (("number", 1), ("boolean", True), ("null", None)):
        yield "$redact", label, "$$KEEP", invalid, "redact.action", None


def ordering():
    for label, value, code in (("numeric", 1, 40156), ("object", {"field1": 1}, 40156), ("empty", "", 40157),
                               ("path", "$x", 40158), ("nul", "te\x00st", 40159), ("dot", "test.string", 40160)):
        yield "$count", label, "n", value, "limits.stage_count", code
    for label, value, code in (("number", 1, 40149), ("null", None, 40149),
                               ("object", {"field1": 1}, 40147), ("name", "field1", 40148)):
        yield "$sortByCount", label, "$v", value, "limits.stage_frequency", code
    for label, value in (("scalar", 1), ("empty", {}), ("text", {"v": "up"}), ("zero", {"v": 0})):
        yield "$sort", label, {"v": 1}, value, "limits.stage_sort", None
    yield "$limit", "zero", 1, 0, "limits.stage_limit", 15958
    for name, code in (("$skip", 5107200), ("$limit", 5107201)):
        yield name, "negative", 1, -1, "limits.stage_range", code
        yield name, "overflow", Long(2**63 - 1), float(2**64), "limits.stage_range", code
        for label, value in (("fraction", 1.25), ("text", "1")):
            yield name, label, 1, value, "limits.stage_limit", None
    yield "$match", "scalar", {"v": 2}, 2, "limits.stage_match", None


def buckets():
    fixed = {"groupBy": "$v", "boundaries": [0, 3]}
    for label, value, code in (("scalar", 1, 40201), ("extra", {**fixed, "unknown": 2}, 40197),
                               ("no_key", {"boundaries": [0, 3]}, 40198), ("no_bounds", {"groupBy": "$v"}, 40198),
                               ("key", {**fixed, "groupBy": "v"}, 40202)):
        yield "$bucket", label, fixed, value, "limits.stage_bucket", code
    for label, bounds, code in (("scalar", 1, 40200), ("empty", [], 40192), ("short", [0], 40192),
                               ("field", [0, "$v"], 40191), ("mixed", [0, "z"], 40193),
                               ("repeat", [0, 3, 3], 40194), ("decreasing", [0, 3, 2], 40194)):
        yield "$bucket", "bounds_" + label, fixed, {**fixed, "boundaries": bounds}, "limits.stage_bucket", code

    auto = {"groupBy": "$v", "buckets": 1}
    for label, value, code in (("scalar", 1, 40240), ("extra", {**auto, "unknown": 2}, 40245),
                               ("no_key", {"buckets": 1}, 40246), ("no_count", {"groupBy": "$v"}, 40246),
                               ("key", {**auto, "groupBy": "v"}, 40239), ("output", {**auto, "output": 2}, 40244)):
        yield "$bucketAuto", label, auto, value, "limits.stage_auto", code
    for label, value, code in (("text", "one", 40241), ("large", Long(2**31), 40242), ("fraction", 1.5, 40242),
                               ("zero", 0, 40243), ("negative", -1, 40243)):
        yield "$bucketAuto", "count_" + label, auto, {**auto, "buckets": value}, "limits.stage_auto", code


def grouped():
    group = {"_id": "$v", "total": {"$sum": 1}}
    for label, bad in (("id", {"total": {"$sum": 1}}), ("scalar", "name"), ("value", {"_id": "$v", "a": 1})):
        yield "$group", label, group, bad, "limits.stage_group", None
    facet = {"rows": [{"$count": "seen"}]}
    for label, bad in (("empty", {}), ("scalar", 1), ("array", []), ("branch", {"rows": {}}),
                       ("name", {"a.b": []})):
        yield "$facet", label, facet, bad, "limits.stage_facet", None
    yield "$facet", "nested", facet, {"rows": [{"$facet": facet}]}, "facet.forbidden", None
    for label, bad, rule, code in (("argument", 1, "sample.shape", 28745),
                                  ("absent", {}, "sample.shape", 28749),
                                  ("text", {"size": "a"}, "sample.shape", 28746),
                                  ("negative", {"size": -1}, "sample.invalid_size", 28747),
                                  ("extra", {"size": 1, "foo": 1}, "sample.shape", 28748)):
        yield "$sample", label, {"size": 1}, bad, rule, code

    dense = {"field": "v", "range": {"bounds": [1, 4], "step": 1}}
    yield "$densify", "field", dense, {**dense, "field": "$v"}, "gaps.field", None
    dates = {**dense, "range": {"bounds": "full", "step": 1, "unit": "day"}}
    yield "$densify", "unit", dense, dates, "gaps.axis", None
    fill = {"output": {"missing": {"value": 1}}}
    for label, spec in (("method", {"method": "unknown"}), ("both", {"method": "locf", "value": 1})):
        yield "$fill", label, fill, {"output": {"missing": spec}}, "gaps.target", None
    yield "$fill", "partition", fill, {**fill, "partitionBy": "$v", "partitionByFields": ["v"]}, "gaps.partition_mode", None
    yield "$fill", "linear", fill, {"output": {"missing": {"method": "linear"}}}, "gaps.order", None

    spec = {"sortBy": {"_id": 1}, "output": {"running": {"$sum": "$v"}}}
    for label, bad in (("sort", {**spec, "sortBy": "invalid"}), ("output", {**spec, "output": "invalid"}),
                       ("unknown", {**spec, "unknown": 1})):
        yield "$setWindowFields", label, spec, bad, "limits.stage_window", None
    nested = [{"$documents": [{"_id": 2, "value": 1}]}]
    for name, foreign in (("$unionWith", {"coll": "extra"}), ("$lookup", {"from": "extra"})):
        spec = {"pipeline": nested}
        if name == "$lookup":
            spec["as"] = "values"
        yield name, "namespace", spec, {**spec, **foreign}, "join.namespace", None
        yield name, "source", spec, {**spec, "pipeline": [{"$match": {}}]}, "join.namespace", None


def document_source(*, driver):
    target = Subject("pipeline", "$documents", "collection")
    m = population(target, [ROW], driver=driver)
    pipeline = [{"$documents": [{"_id": 1, "n": 2}]}]
    m.issue({"aggregate": 1, "pipeline": pipeline, "cursor": {}})
    m.issue({"aggregate": m.collection, "pipeline": pipeline, "cursor": {}})
    return calculated_failure(m, target, "documents.position")


def recursive(*, driver):
    # The same collection supplies both the seed and two graph vertices.
    rows = [{"_id": 1, "key": "a", "next": "b"}, {"_id": 2, "key": "b", "next": "c"}]
    for label, bad in (("negative", -1), ("fraction", 0.5)):
        target = Subject("pipeline", "$graphLookup", label)
        m = population(target, rows, driver=driver)
        for limit in (1, bad):
            options = {"from": m.collection, "startWith": "$next", "connectFromField": "next",
                       "connectToField": "key", "as": "links", "maxDepth": limit}
            pipeline = [{"$graphLookup": options}, {"$sort": {"_id": 1}}]
            m.issue({"aggregate": m.collection, "pipeline": pipeline, "cursor": {}},
                    sources={m.collection: rows})
        yield calculated_failure(m, target, "graph.invalid_depth")


def plane_index(collection):
    return index(collection, "2d")


def proximity(*, driver):
    options = {"near": [0, 0], "distanceField": "distance"}
    for label, arg, code in (("key_type", {"key": 1}, 14), ("key_name", {"key": ""}, 2),
                             ("negative", {"distanceMultiplier": -1.0}, 2), ("limit", {"limit": 1}, 50858),
                             ("num", {"num": 1}, 50857), ("start", {"start": {}}, 50856),
                             ("point", {}, 5860400)):
        target = Subject("pipeline", "$geoNear", label)
        m = population(target, plane(), driver=driver, index=plane_index)
        m.issue({"aggregate": m.collection, "pipeline": [{"$geoNear": options}], "cursor": {}})
        invalid = {**options, **arg} if arg else {"distanceField": "distance"}
        cmd = {"aggregate": m.collection, "pipeline": [{"$geoNear": invalid}], "cursor": {}, "$db": m.database}
        yield reject(m, target, cmd, ("limits.stage_near",), code)


def writes(*, driver):
    for name in ("$out", "$merge"):
        target = Subject("pipeline", name, "terminal")
        o = Output(("c_" if driver else "w_") + target.name)
        o.insert(o.source, [ROW])
        emit = {name: o.destination.collection}
        o.run([{"$set": {"copy": 1}}, emit])
        o.run([{"$set": {"copy": 2}}, emit, {"$limit": 1}])
        step = o.steps.pop()
        require("output.terminal" in step.rules and step.expect == fail(), "terminal output rejection")
        o.steps.append(Rejection(step.rules, step.request, failure(None), subject=target))
        o.read(o.destination)
        yield replace(o.finish(), name=target.name)


def zero_skip(*, driver):
    # The manual says positive. The release requires the complete stream.
    for label, zero in (("zero", 0), ("zero_long", Long(0))):
        target = Subject("pipeline", "$skip", label)
        rows = [ROW, {**ROW, "_id": 2}]
        if type(zero) is Long:
            rows = [{"_id": i, "x": 4, "y": i} for i in range(20)]
        m = population(target, rows, driver=driver)
        stages = [{"$sort": {"_id": 1}}, {"$skip": zero}]
        if type(zero) is Long:
            stages.append({"$limit": Long(2**63 - 1)})
        m.issue({"aggregate": m.collection, "pipeline": stages, "cursor": {}})
        control = m.steps[-1]
        m.steps[-1] = replace(control, review=SourceReview("limits.positive_skip", failure(None)))
        invalid = [stages[0], {"$skip": -1}, *stages[2:]]
        cmd = {**control.request, "pipeline": invalid}
        yield reject(m, target, cmd, ("limits.stage_range",), 5107200)


def cases(*, driver):
    from .bucket_cases import preferred_trials

    yield from preferred_trials(driver=driver)
    for family in (transformation, ordering, buckets, grouped):
        for name, label, valid, invalid, rule, code in family():
            rows, prefix = [ROW], []
            if name in ("$skip", "$limit"):
                rows.append({**ROW, "_id": 2})
                prefix.append({"$sort": {"_id": 1}})
            target = Subject("pipeline", name, label)
            yield aggregate(target, rows, [*prefix, {name: valid}], [*prefix, {name: invalid}], rule, code,
                            driver=driver)
    yield document_source(driver=driver)
    yield from zero_skip(driver=driver)
    yield from recursive(driver=driver)
    yield from proximity(driver=driver)
    yield from writes(driver=driver)
