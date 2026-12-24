"""Physical BSON of empty encrypted-field metadata and plaintext operations on public fields."""

from copy import deepcopy
from dataclasses import replace

from . import encrypted_catalog as qe, encrypted_crud as crud
from .declared_catalog import rejected
from .operator_trials import WIRE
from .option_pairs import monitored
from .terms import Step, ok, require


PREFIX = "typed_schema_"
SUITE = "declaration-encryption"
FIELDS = "encryptedFields."
ITEM = FIELDS + "fields[]."
RETIRED = FIELDS + "eccCollection"
INFO = "encryptionInformation"
CONFIG = (
    *(FIELDS + field for field in ("escCollection", "ecocCollection", "fields")),
    *(ITEM + field for field in ("keyId", "path", "bsonType", "queries")),
    *(ITEM + form + "." + field for form in ("queries", "queries[]") for field in qe.RANGE),
    RETIRED,
)


def inputs():
    for field in CONFIG:
        yield "create", field
    for verb in (*crud.VERBS, qe.COMPACT):
        key = "nsInfo[]." + INFO if verb == "bulkWrite" else INFO
        if verb != "bulkWrite":
            yield verb, key
        for name in ("type", "schema", "crudProcessed"):
            yield verb, key + "." + name


def declare(label, path):
    c = qe.Catalog(label)
    options = qe.encrypted(qe.RANGE, array="queries[]" in path, **qe.STATES)
    if path == RETIRED:
        options["eccCollection"] = qe.OLD_CACHE
    request = {"create": qe.RECORDS, "encryptedFields": options, "$db": c.db}
    control = Step((*WIRE, "qe.create"), request, ok())
    c.steps.append(rejected(control, path, "declaration.encrypted_field"))
    for name in (qe.RECORDS, qe.ESC, qe.ECOC, qe.OLD_CACHE):
        c.listed(name, False)
    if path == RETIRED:
        # Even a valid string for the old cache is disallowed in this release.
        c.add("removed", {"create": qe.RECORDS, "encryptedFields": options}, qe.REJECT)
        for name in (qe.RECORDS, qe.ESC, qe.ECOC, qe.OLD_CACHE):
            c.listed(name, False)
        options = {k: v for k, v in options.items() if k != "eccCollection"}
    c.create(options)
    c.listed(qe.OLD_CACHE, False)
    return c.finish()


def operation(label, verb, path):
    m, opts = crud.fixture(label)
    extra = crud.envelope(m.database + "." + m.collection, opts, "explicit")
    reads = crud.finish(deepcopy(m)).steps[-3:]
    crud.operation(m, verb)
    step = m.steps.pop()
    body = dict(step.request)
    if verb == "bulkWrite":
        only, = body["nsInfo"]
        body["nsInfo"] = [{**only, **extra}]
    else:
        body.update(extra)
    control = replace(step, request=body, rules=(*step.rules, "qe.info_" + verb.lower()))
    m.steps.append(rejected(control, path, "declaration.information"))
    m.steps.extend(reads)
    m.steps.append(control)
    return crud.finish(m)


def compact(label, path):
    plan = qe.compact(label, information=True)
    i, = (i for i, step in enumerate(plan.steps) if step.command == qe.COMPACT)
    before, good, after = plan.steps[:i], plan.steps[i], plan.steps[i + 1:]
    bad = rejected(good, path, "declaration.compaction_info")
    # Reuse the checked owner UUID. Require all three empty collections,
    # no temporary collection and no legacy state after either request.
    return replace(plan, steps=(*before, bad, *after, good, *after))


def history(verb, path, *, driver):
    require((verb, path) in inputs(), "reviewed encryption declaration")
    suffix = path.replace("[]", "_a").replace(".", "_")
    label = ("c_" if driver else "w_") + verb + "_" + suffix
    short = ("c" if driver else "w") + str(list(inputs()).index((verb, path)))
    if verb == "create":
        plan = declare(short, path)
    elif verb == qe.COMPACT:
        plan = compact(short, path)
    else:
        plan = operation(short, verb, path)
    return replace(plan, name=PREFIX + label)


def histories(*, driver):
    for verb, path in inputs():
        raw = history(verb, path, driver=driver)
        yield monitored(raw, "client.declared_encryption") if driver else raw
