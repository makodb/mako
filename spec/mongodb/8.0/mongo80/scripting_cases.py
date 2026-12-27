"""Deprecated script operators remain part of the 8.0 interface."""

from dataclasses import replace

from . import scripting as js
from .array_cases import project
from .client import Client
from .histories import read_all
from .model import Model
from .placement import cursor
from .terms import Code, Long, Number, SourceReview, Step, fail


def rows():
    return [{"_id": i, "v": v, "team": "a" if i < 4 else "b", "list": [{"v": v}]}
            for i, v in enumerate((-2, 1, 3, 5, 2), 1)]


def scripts():
    return [{"_id": 1, "v": js.PREDICATE}, {"_id": 2, "v": Code(js.PREDICATE)},
            {"_id": 3, "v": Code(js.PREDICATE, {})},
            {"_id": 4, "v": Code("function() { return offset; }", {"offset": Long(2)})}]


def seed(label, data=None):
    name = "script_" + label
    model = Model(name, name)
    model.issue({"insert": name, "documents": rows() if data is None else data})
    return model


def expr(body=js.SCALE, args=("$v", 3), lang="js"):
    return {"$function": {"body": body, "args": list(args) if type(args) is tuple else args, "lang": lang}}


def functions():
    return project(triple=expr(), negative=expr(Code(js.SCALE), ("$v", -2)), constant=expr(js.CONSTANT, ()))


def find(name, body):
    return {"find": name, "filter": {"$where": body}, "sort": {"_id": 1}}


def aggregate(name, stages):
    return {"aggregate": name, "pipeline": stages, "cursor": {}}


def reject(model, rule, cmd):
    model.steps.append(Step(("wire.frame", "wire.body", rule), {**cmd, "$db": model.database}, fail()))


def sleeping():
    def operation(name, collection, body):
        query = {"$where": body}
        if name == "find":
            return {"find": collection, "filter": query}
        return {"update": collection, "updates": [{"q": query, "u": {"$set": {"a": "bar"}}}]}

    for name in ("find", "update"):
        for label, body in (("zero", "sleep(0) || true"), ("elapsed", js.MEASURE), ("deadline", js.PAUSE)):
            m = seed("sleep_" + name + "_" + label, [{"_id": 1}])
            cmd = operation(name, m.collection, body)
            if label == "deadline":
                # No match can be produced in time. Leave the seed unchanged.
                m.steps.append(Step(("wire.frame", "wire.body", "script.sleep_limit"),
                                    {**cmd, "maxTimeMS": 40, "$db": m.database}, fail(50)))
            else:
                m.issue(cmd)
            read_all(m)
            yield m.finish()


def histories():
    yield from sleeping()
    m = seed("types", scripts())
    read_all(m)
    yield m.finish()

    for label, body in (("expression", js.EXPRESSION), ("function", js.PREDICATE),
                        ("code", Code(js.PREDICATE)), ("alias", js.ALIAS)):
        m = seed("where_" + label)
        m.issue(find(m.collection, body))
        m.issue({"find": m.collection, "filter": {"team": "a", "$where": body}, "sort": {"_id": 1}})
        yield m.finish()

    m = seed("values")
    m.issue(aggregate(m.collection, functions()))
    yield m.finish()

    for label, selector in (("scoped", {"$where": Code(js.PREDICATE, {"x": 1})}),
                            ("wrong", {"$where": True}),
                            ("inside", {"list": {"$elemMatch": {"$where": js.EXPRESSION}}})):
        m = seed("reject_" + label)
        reject(m, "script.nested" if label == "inside" else "script.where_type",
               {"find": m.collection, "filter": selector})
        read_all(m)
        yield m.finish()

    for label, expression in (("language", expr(lang="other")), ("body", expr(2)),
                              ("arguments", expr(args=2)), ("scope", expr(Code(js.SCALE, {"x": 1})))):
        m = seed("reject_" + label)
        reject(m, "script.function_shape", aggregate(m.collection, project(result=expression)))
        read_all(m)
        yield m.finish()

    m = Model("script_validator", "items", "catalog_script_validator")
    reject(m, "script.validator", {"create": m.collection, "validator": {"$expr": expr()}})
    # An invalid predicate must leave the name free for an ordinary create.
    m.issue({"create": m.collection})
    yield m.finish()
    yield from reductions()


def clients():
    c = Client("script_storage")
    c.insert(scripts(), many=True)
    c.find({}, sort={"_id": 1}, batchSize=3)
    yield c.finish()
    c = Client("script_predicate")
    c.insert(rows(), many=True)
    c.find({"$where": Code(js.PREDICATE)}, sort={"_id": 1}, batchSize=2)
    yield c.finish()
    c = Client("script_projection")
    c.insert(rows(), many=True)
    c.aggregate(functions(), batchSize=2)
    yield c.finish()
    c = Client("script_means")
    c.insert(ratings(), many=True)
    c.aggregate(group(), wrapped=True)
    c.aggregate(named_group())
    c.aggregate(bucket(automatic=False))
    yield c.finish()


def ratings():
    return [{"_id": i, "g": (i + 1) // 2, "v": v} for i, v in enumerate((-2, 7, 5, 9), 1)]


def mean(final=True):
    spec = {"init": Code(js.INIT), "accumulate": js.ADD, "accumulateArgs": ["$v"],
            "merge": Code(js.MERGE), "lang": "js"}
    if final:
        spec["finalize"] = js.MEAN
    return {"$accumulator": spec}


def weighted(key):
    return {"$accumulator": {"init": js.WEIGHT, "initArgs": [key, 1], "accumulate": Code(js.WEIGH),
                             "accumulateArgs": ["$v"], "merge": js.COMBINE,
                             "finalize": Code(js.TOTAL), "lang": "js"}}


def group(*, dynamic=False):
    outputs = {"value": weighted("$g")} if dynamic else {"mean": mean(), "state": mean(False)}
    return [{"$group": {"_id": "$g", **outputs}}, {"$sort": {"_id": 1}}]


def named_group(field="g", arg="$g"):
    return [{"$group": {"_id": {field: "$g"}, "value": weighted(arg)}}]


def scalar_group():
    m = seed("dynamic", ratings())
    # Independent extrapolation from the named example, using the original
    # input field to initialize each weight before folding.
    totals = {}
    for row in ratings():
        k = row["g"]
        totals[k] = totals.get(k, 0) + (2 if k == 1 else 1) * row["v"]
    comparison = cursor([{"_id": k, "value": Number(v)} for k, v in sorted(totals.items())],
                        m.database + "." + m.collection)
    for prefix in ([], [{"$sort": {"_id": -1}}]):
        m.issue(aggregate(m.collection, prefix + group(dynamic=True)))
        step = m.steps[-1]
        m.steps[-1] = replace(step, review=SourceReview("script.scalar_init", comparison))
    return m.finish()


def bucket(*, automatic, key=1):
    output = {"weighted": weighted(key), "mean": mean()}
    if automatic:
        return [{"$bucketAuto": {"groupBy": "$g", "buckets": 2, "output": output}}]
    return [{"$bucket": {"groupBy": "$g", "boundaries": [1, 2, 3], "output": output}}]


def reductions():
    yield scalar_group()
    for label, stages in (("means", group()), ("named", named_group()),
                          ("alias", named_group("alias", "$alias")), ("original", named_group("alias")),
                          ("bucket", bucket(automatic=False)), ("automatic", bucket(automatic=True))):
        m = seed(label, ratings())
        m.issue(aggregate(m.collection, stages))
        m.issue(aggregate(m.collection, [{"$sort": {"_id": -1}}, *stages]))
        yield m.finish()
    cases = [("auto_init", bucket(automatic=True, key="$g"))]
    for field, value in (("init", 2), ("lang", "other"), ("merge", None), ("accumulate", 3),
                         ("accumulateArgs", 1), ("finalize", True), ("initArgs", 3)):
        spec = mean()["$accumulator"]
        if value is None:
            del spec[field]
        else:
            spec[field] = value
        cases.append((field, [{"$group": {"_id": "$g", "v": {"$accumulator": spec}}}]))
    for label, stages in cases:
        m = seed("invalid_acc_" + label, ratings())
        reject(m, "script.auto_init" if label == "auto_init" else "script.acc_shape",
               aggregate(m.collection, stages))
        read_all(m)
        yield m.finish()


DISABLED = "no-scripting"


def prohibited(name):
    from . import map_reduce as mr
    yield find(name, js.EXPRESSION)
    yield aggregate(name, functions())
    yield aggregate(name, group())
    yield mr.command(name, mr.INLINE)


def disabled():
    for index, cmd in enumerate(prohibited("items")):
        name = "script_off_" + str(index)
        m = Model(name, "items", "catalog_" + name)
        m.issue({"insert": m.collection, "documents": ratings()})
        reject(m, "script.disabled", cmd)
        read_all(m)
        yield replace(m.finish(), profile=DISABLED)
    m = seed("off_types", scripts())
    read_all(m)
    yield replace(m.finish(), profile=DISABLED)
    from . import map_reduce as mr
    o = mr.example("off")
    o.insert(o.destination, [{"_id": 8, "value": 10}])
    cmd = mr.command(o.source.collection, {"replace": o.destination.collection})
    o.steps.append(Step((*mr.WIRE, "script.disabled"), {**cmd, "$db": o.source.database}, fail()))
    o.read(o.destination)
    o.read(o.source)
    yield o.finish(DISABLED)


def disabled_clients():
    from .terms import Contains, Kind
    c = Client("no_script")
    c.insert(ratings(), many=True)
    for cmd in prohibited(c.collection):
        c.call("command_simple", {"command": cmd}, ("client.no_script",), [cmd],
               success=False, reply=fail(),
               error=Contains({"domain": "server", "message": Kind.NONEMPTY, "code": Kind.INTEGER}))
    c.find({}, sort={"_id": 1})
    yield replace(c.finish(), profile=DISABLED)
