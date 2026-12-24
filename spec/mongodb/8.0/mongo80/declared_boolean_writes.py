"""Optional Boolean controls with exact write and catalog postconditions."""

from dataclasses import replace

from . import collation_catalog as locale, declared_administration as admin, declared_booleans as flags
from . import declared_catalog, empty_timestamps as stamp, legacy_fields as legacy, shape_option_pairs
from .option_pairs import monitored
from .terms import Contains, History, ok


SUITE = "declaration-boolean-writes"
PREFIX = "typed_boolean_write_"
WRITES = ("insert", "update", "findAndModify", "delete", "bulkWrite")
STAMP = "declaration.optional_timestamp"
CATALOG = "declaration.optional_catalog"


def deletion(side):
    case = legacy.Case("boolean_delete_" + side)
    case.seed()
    case.add("legacy.remove", {**legacy.command("delete"), stamp.OPTION: True}, ok(n=1))
    case.check([legacy.TWO])
    return case.finish()


def write(command, side):
    suffix = "_bool_" + side
    if command == "insert":
        plan = stamp.insertion(True, suffix=suffix)
    elif command == "bulkWrite":
        plan = stamp.multi(True, suffix=suffix, sequences=False)
    elif command == "delete":
        plan = deletion(side)
    else:
        plan = stamp.update(command, "replace", False, True, suffix=suffix)
    *setup, control, read = plan.steps
    rows = setup[0].request["documents"] if setup else []
    old = replace(read, expect=stamp.cursor(rows, read.expect.fields["cursor"].fields["ns"]))
    steps = list(setup)
    for bad in flags.errors(control, stamp.OPTION, rule=STAMP):
        steps.extend((bad, old))
    steps.extend((control, read))
    return History(PREFIX + command, tuple(steps))


def collation(side):
    c = locale.Catalog("boolean_" + side)
    mode = locale.en(backwards=True)
    c.metadata(exists=False)
    c.create("locale_us", collation=mode)
    absent, control = c.steps
    effective = locale.effective(mode)
    c.metadata(options=Contains({"collation": effective}))
    c.indexes([locale.index(locale.PRIMARY, collation=effective)])
    steps = [absent]
    for bad in flags.errors(control, "collation.backwards", rule=CATALOG):
        steps.extend((bad, absent))
    return History(PREFIX + "backwards", (*steps, *c.steps[1:]))


def catalog(side):
    yield collation(side)
    # Use a separate namespace from the original binary contrast.
    name = "catalog_bool_" + side
    create, _, before, valid, after = declared_catalog.cases(name, "createIndexes", "returnOnStart")
    errors = flags.errors(valid, "returnOnStart", rule=CATALOG)
    yield History(PREFIX + "index", (create, *errors, before, valid, after), "replica")
    for field in ("strict", "deprecationErrors"):
        plan = admin.api_version("bool_" + side + "_" + field)
        seed, build, _, strict, loose = plan.steps
        errors = flags.errors(strict, "apiParameters." + field, rule=CATALOG)
        yield History(PREFIX + field, (seed, build, *errors, strict, loose))

    path = "settings.reject"
    plan = shape_option_pairs.setting_case(PREFIX + "reject", "bool_" + side, path)
    seed, build, _, before, valid, *after = plan.steps
    errors = flags.errors(valid, path, manual=True, rule=CATALOG)
    yield replace(plan, steps=(seed, build, *errors, before, valid, *after))


def independent(plan, index):
    if plan.name.endswith("_reject"):
        return index > 2 and index != 7
    if plan.name.endswith(("_strict", "_deprecationErrors")):
        return index > 2
    return True


def histories(*, driver):
    side = "c" if driver else "w"
    for plan in (*(write(c, side) for c in WRITES), *catalog(side)):
        yield monitored(plan, "client.optional_writes") if driver else plan
