"""BSON null upserts and count predictions for replacement inputs."""

from copy import deepcopy
from dataclasses import replace

from . import bulk, bulk_client, stable_client
from .client import Client, ClientHistory, ComparedCall
from .model import Model
from .terms import Long, Number, OrderedDocument, SourceReview, require, same_pattern

UPDATE = "update.null_id"
BULK = "bulk.null_id"
SINGLE = "client.null_upsert"
CLIENT = "client.bulk_null_id"
PREFIX = "null_upsert_"
KINDS = ("updateOne", "updateMany", "replaceOne")
INPUT = "update.replace_input"
OUTPUT = "update.replace_image"
C_INPUT = "client.replace_input"
C_OUTPUT = "client.replace_image"
BULK_OUTPUT = "bulk.replace_image"
CLIENT_OUTPUT = "client.bulk_replace_image"


def ordinary_review(call, driver, stored):
    """Test both meanings of an unchanged replacement on exactly the same request."""
    if driver:
        observed = deepcopy(call.expect)
        op, = observed.fields["events"][0]["command"].fields["updates"]
        require({"_id": stored["_id"], **op.fields["u"]} == stored, "identical stored fields")
        op.fields["u"] = OrderedDocument(op.fields["u"])
        call = replace(call, rules=(*call.rules, C_INPUT), expect=observed)
        image = deepcopy(observed)
        image.fields["reply"].fields["modifiedCount"] = 0
        return ComparedCall.alongside(call, C_OUTPUT, image)
    statement, = call.request["updates"]
    require({"_id": stored["_id"], **statement["u"]} == stored, "identical stored fields")
    image = deepcopy(call.expect)
    image.fields["nModified"] = Number(0, True)
    return replace(call, rules=(*call.rules, INPUT), review=SourceReview(OUTPUT, image))


def ops(kind):
    for value in (1, 2, 2):
        mod = {"value": value}
        yield {"q": {"_id": None}, "u": mod if kind == "replaceOne" else {"$set": mod},
               "upsert": True, "multi": kind == "updateMany"}


def ordinary(kind, driver):
    name = PREFIX + kind
    c, m = Client(name), Model(name, name)
    for i, op in enumerate(ops(kind)):
        if driver:
            c.update(op["q"], op["u"], many=op["multi"], upsert=True, replace=kind == "replaceOne")
            call = c.calls[-1]
            c.calls[-1] = replace(call, rules=(*call.rules, SINGLE))
        else:
            m.issue({"update": name, "updates": [op]})
        if kind == "replaceOne" and i == 2:
            calls = c.calls if driver else m.steps
            calls[-1] = ordinary_review(calls[-1], driver, {"_id": None, "value": 2})
        if driver:
            c.find({})
        else:
            m.issue({"find": name})
    return c.finish() if driver else m.finish()


def controls(driver):
    """Same stored document with the identifier omitted, supplied first or supplied last."""
    row = {"_id": 7, "value": 2}
    for label, doc in (("omitted", {"value": 2}), ("first", row), ("last", {"value": 2, "_id": 7})):
        name = PREFIX + "control_" + label
        selector = {"_id": 7}
        if driver:
            c = Client(name)
            c.insert([row])
            c.update(selector, doc, replace=True)
            c.calls[-1] = ordinary_review(c.calls[-1], True, row)
            c.find({})
            yield c.finish()
        else:
            m = Model(name, name)
            m.issue({"insert": name, "documents": [row]})
            m.issue({"update": name, "updates": [{"q": selector, "u": doc}]})
            m.steps[-1] = ordinary_review(m.steps[-1], False, row)
            m.issue({"find": name})
            yield m.finish()


def grouped(kind, verbose, driver):
    name = PREFIX + "bulk_" + kind + "_" + str(int(verbose))
    if driver:
        ns = "contract." + name
        change = "replacement" if kind == "replaceOne" else "update"
        models = [{kind: {"namespace": ns, "filter": op["q"], change: op["u"], "upsert": True}}
                  for op in ops(kind)]
        call, state = bulk_client.execute({}, {"models": models, "verboseResults": verbose})
        call = replace(call, rules=(*call.rules, CLIENT))
        if kind == "replaceOne":
            image = deepcopy(call.expect)
            result = image.fields["result"]
            result["modifiedCount"] = Long(1)
            if verbose:
                result["updateResults"]["2"]["modifiedCount"] = Long(0)
            call = ComparedCall.alongside(call, CLIENT_OUTPUT, image)
        return ClientHistory("driver-" + name, (call, *bulk_client.readback(state)))
    m = bulk.Bulk(name, names=("items",))
    requests = [{"update": 0, "filter": op["q"], "updateMods": op["u"],
                 "multi": op["multi"], "upsert": True} for op in ops(kind)]
    m.issue(requests, errors_only=not verbose, batch_size=1 if verbose and kind != "replaceOne" else None)
    if kind == "replaceOne":
        image = deepcopy(m.steps[0].expect)
        image.fields["nModified"] = 1
        if verbose:
            item = image.fields["cursor"].fields["firstBatch"].members[2]
            require(item.fields["idx"] == 2, "third replacement")
            item.fields["nModified"] = 0
        m.steps[0] = replace(m.steps[0], review=SourceReview(BULK_OUTPUT, image))
    return m.finish()


def plans(driver):
    for kind in KINDS:
        yield ordinary(kind, driver)
        for verbose in (True, False):
            yield grouped(kind, verbose, driver)
    yield from controls(driver)


def histories(driver):
    return stable_client.ordinary(plans(True)) if driver else plans(False)


def registered(plan, driver):
    return any(p.name == plan.name and same_pattern(p, plan) for p in histories(driver))
