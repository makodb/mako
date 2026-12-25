"""The same comparison applies inside find and both modification images."""

from dataclasses import replace

from . import collated_projections
from .atomic_client import AtomicClient
from .model import Model
from .terms import require


RULE = "project.collated_images"
CLIENT = "client.collated_images"
ORDER = {"_id": 1}


def prepare(name, default, rows, *, driver):
    model = AtomicClient(name) if driver else Model(name, "words", "catalog_" + name)
    if default:
        create = {"create": model.collection, "collation": default}
        if driver:
            reply = model.catalog.transition(create, "contract", model.collection, model.data, set())
            model.call("write_command_with_opts", {"command": create}, ("client.write_command",),
                       [create], reply=reply)
        else:
            model.issue(create)
    if driver:
        model.insert(rows, many=True)
    else:
        model.issue({"insert": model.collection, "documents": rows})
    return model


def history(label, default, rows, spec, modes, *, driver):
    model = prepare("image_collation_" + label, default, rows, driver=driver)
    require("marker" not in spec and all("version" not in row for row in rows), "fresh fields")
    projection = {**spec, "marker": "$version"}
    for n, mode in enumerate(modes):
        opts = {"collation": mode} if mode else {}
        if driver:
            model.find({}, projection=projection, sort=ORDER, **opts)
            call = model.calls[-1]
            model.calls[-1] = replace(call, rules=(*call.rules, CLIENT))
        else:
            model.issue({"find": model.collection, "filter": {}, "projection": projection, "sort": ORDER, **opts})
            step = model.steps[-1]
            model.steps[-1] = replace(step, rules=(*step.rules, RULE))
        for value, after in ((2 * n + 1, False), (2 * n + 2, True)):
            update = {"$set": {"version": value}}
            if driver:
                args = {"filter": {}, "sort": ORDER, "projection": projection, "update": update, **opts}
                if after:
                    args["returnDocument"] = "After"
                call = model.modify("findOneAndUpdate", args)
                model.calls[-1] = replace(call, rules=(*call.rules, CLIENT))
                model.find({}, sort=ORDER)
            else:
                cmd = {"findAndModify": model.collection, "query": {}, "sort": ORDER,
                       "fields": projection, "update": update, **opts}
                if after:
                    cmd["new"] = True
                model.issue(cmd)
                step = model.steps[-1]
                model.steps[-1] = replace(step, rules=(*step.rules, RULE))
                model.issue({"find": model.collection, "sort": ORDER})
    return model.finish()


def histories():
    for case in collated_projections.cases():
        yield history(*case, driver=False)


def clients():
    for case in collated_projections.cases():
        yield history(*case, driver=True)
