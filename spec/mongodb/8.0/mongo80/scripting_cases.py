"""Deprecated script operators remain part of the 8.0 interface."""

from . import scripting as js
from .array_cases import project
from .client import Client
from .histories import read_all
from .model import Model
from .terms import Code, Long, Step, fail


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


def histories():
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
