"""One-field value changes under a fixed validation mode or collection filter."""

from dataclasses import replace

from . import inspection
from .database_hash import DatabaseHash
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import History, Ref, Step


SUITE = "diagnostic-values"
PREFIX = "diagnostic_value_"
CONFLICTS = (("metadata", "full"), ("metadata", "repair"), ("metadata", "checkBSONConformance"),
             ("repair", "checkBSONConformance"))


def modes(name, a, b):
    model = inspection.setup("flags_" + name.removeprefix(PREFIX).replace("checkBSONConformance", "bson"))
    for left, right in ((True, False), (True, True), (False, True)):
        inspection.examine(model, {a: left, b: right})
        step = model.steps[-1]
        expect = failure(None) if left and right else step.expect
        model.steps[-1] = replace(step, rules=(*step.rules, "inspect.mode_switch"), expect=expect)
        inspection.identity(model, Ref)
    return replace(inspection.finish(model), name=name)


def list_members(name):
    catalog = DatabaseHash("catalog_" + name)
    selected = ["base", "other"]
    catalog.measure(selected)
    control = catalog.steps[-1].request
    for item in (7, None, {"name": "other"}, ["other"]):
        cmd = {**control, "collections": ["base", item]}
        error = failure(None)
        expect = replace(error, absent=(*error.absent, "collections", "uuids", "md5"))
        catalog.steps.append(Step((*WIRE, "stats.name_list"), cmd, expect))
        catalog.measure(selected)
    catalog.measure(["base"])
    catalog.measure(selected)
    return History(name, tuple(catalog.steps))


def histories(*, driver):
    name = PREFIX + ("c_" if driver else "w_")
    for a, b in CONFLICTS:
        program = modes(name + a + "_" + b, a, b)
        yield monitored(program, "client.diagnostic_values") if driver else program
    program = list_members(name + "collections")
    yield monitored(program, "client.diagnostic_values") if driver else program


def independent(plan, index):
    # Continue only after setup and all bindings used by later positions.
    if plan.name.endswith("_collections"):
        return 5 < index < len(plan.steps) - 1
    return index > 3
