"""Release delete parser cases and Queryable Encryption topology controls."""

from dataclasses import replace

from . import encrypted_crud as qe, write_option_pairs as writes
from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import monitored, rejection
from .terms import Number, Step, ok, require


SUITE = "write-option-boundaries"
LIMIT = "deletes[].limit"
SCHEMA = "nsInfo[].encryptionInformation"
VALUES = {"negative": -1, "above": 2, "fraction": 0.5}


def deletion(case, multiple, *, driver, sequence=False):
    require(not (driver and sequence), "the simple command API supplies a body")
    label = "write_boundary_delete_" + case + ("_all" if multiple else "_one") + ("_sequence" if sequence else "")
    coll = ("c_" if driver else "w_") + label
    m = Model(label, coll)
    m.issue({"insert": coll, "documents": writes.ROWS})
    q = {"k": 9} if multiple else {"_id": 1}
    rules = (*WIRE, "option.limit_number")
    section = "deletes" if sequence else None
    if section:
        rules += ("wire.sequence",)

    def request(limit):
        return {"delete": coll, "deletes": [{"q": q, "limit": limit}], "$db": "contract"}

    invalid = LIMIT if case == "fraction" else None
    m.steps.append(Step(rules, request(VALUES[case]), failure(9), section, invalid_type=invalid))
    m.steps.append(writes.observe(coll, writes.ROWS))
    count = 2 if multiple else 1
    m.steps.append(Step(rules, request(0 if multiple else 1), ok(n=Number(count, True)), section))
    m.steps.append(writes.observe(coll, writes.ROWS[count:]))
    return m.finish()


def unique(limit, *, driver, sequence=False):
    """The first delete can affect only one document. Repeating it must affect none."""
    require(type(limit) is int and limit in (0, 1) and not (sequence and driver), "legal limit and transport")
    label = "write_boundary_unique_" + str(limit) + ("_sequence" if sequence else "")
    coll = ("c_" if driver else "w_") + label
    m = Model(label, coll)
    m.issue({"insert": coll, "documents": writes.ROWS, "ordered": True})
    section = "deletes" if sequence else None
    rules = (*WIRE, "option.limit_unique", *(("wire.sequence",) if sequence else ()))
    for bound, n in ((limit, 1), (1, 0)):
        request = {"delete": coll, "deletes": [{"q": {"_id": 1}, "limit": bound}], "$db": "contract"}
        m.steps.append(Step(rules, request, ok(n=Number(n, True)), section))
        m.steps.append(writes.observe(coll, writes.ROWS[1:]))
    return m.finish()


def standalone(*, driver):
    # Reuse the exact typed request from the supported profile.
    plan = writes.history("bulkWrite", SCHEMA, driver=driver)
    seed, _, unchanged, control, _ = plan.steps
    denied = Step((*WIRE, "option.bulk_unsupported"), control.request, failure(None))
    return replace(plan, name="write_boundary_standalone", profile="standalone", steps=(seed, denied, unchanged))


def declared(*, driver):
    """Use a declared field and both state collections. No encrypted value is needed."""
    m, options = qe.fixture("boundary_c" if driver else "boundary_w")
    info = qe.envelope(m.database + "." + m.collection, options, "explicit")
    qe.operation(m, "find")
    before = m.steps.pop()
    qe.operation(m, "bulkWrite")
    valid = m.steps.pop()
    namespace, = valid.request["nsInfo"]
    request = {**valid.request, "nsInfo": [{**namespace, **info}]}
    rules = (*valid.rules, "qe.info_bulkwrite", "option.bulk_declared")
    m.steps.append(rejection(rules, request, SCHEMA, "option.write_type"))
    m.steps.append(before)
    m.steps.append(replace(valid, rules=rules, request=request))
    return replace(qe.finish(m), name="write_boundary_declared")


def independent(plan, index):
    # The declared fixture has already established all collections and
    # observed the owner identity before the six independent commands.
    return not plan.name.endswith("_declared") or index > len(plan.steps) - 6


def histories(*, driver):
    for limit in (0, 1):
        plan = unique(limit, driver=driver)
        yield monitored(plan) if driver else plan
        if not driver:
            yield unique(limit, driver=False, sequence=True)
    for case in VALUES:
        for multiple in (False, True):
            plan = deletion(case, multiple, driver=driver)
            yield monitored(plan) if driver else plan
            if not driver:
                yield deletion(case, multiple, driver=False, sequence=True)
    for factory in (standalone, declared):
        plan = factory(driver=driver)
        yield monitored(plan) if driver else plan
