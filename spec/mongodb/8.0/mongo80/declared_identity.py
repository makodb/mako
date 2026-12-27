"""Keep BSON widths and UUID subtypes distinct at command and operation boundaries."""

from dataclasses import replace

from . import collection_guards as guards
from .model import Model
from .operator_trials import WIRE, failure
from .option_pairs import monitored
from .terms import Binary, Long, Step, require


PREFIX = "typed_identity_"
SUITE = "declaration-identity"
SINGLE = "stmtId"
VECTOR = "stmtIds"
UUID = "collectionUUID"
BULK = "nsInfo[].collectionUUID"


def subjects():
    for verb in guards.VERBS:
        yield verb, BULK if verb == "bulkWrite" else UUID
    for verb in guards.WRITES:
        yield verb, SINGLE
        yield verb, VECTOR
    yield "findAndModify", SINGLE


def with_value(cmd, path, value):
    if path == BULK:
        entry, = cmd["nsInfo"]
        return {**cmd, "nsInfo": [{**entry, UUID: value}]}
    return {**cmd, path: value}


def values(m, path):
    if path in (UUID, BULK):
        # Keep a full 16 bytes in both cases. The generic subtype alone
        # contradicts the UUID declaration, regardless of the payload.
        return m.state.catalog.identity, (Binary(bytes(range(16)), 0), "00112233-4455-6677-8899-aabbccddeeff")
    if path == SINGLE:
        return 7, (Long(7), 7.0, Binary(b"wrong"))
    require(path == VECTOR, "statement vector")
    return [7, 8], ([7, Long(8)], [7, 8.0], Binary(b"wrong"))


def history(verb, path, *, driver):
    require((verb, path) in subjects(), "reviewed identity input")
    name = PREFIX + verb + "_" + path.split(".")[-1] + ("_c" if driver else "_w")
    m = guards.setup(name)
    if verb == "dropIndexes":
        guards.operation(m, "createIndexes")
    correct, wrong = values(m, path)
    pre = len(m.steps)
    guards.inspect(m)
    initial = m.steps[pre:]
    before = m.collection
    if verb == "findAndModify":
        m.issue({verb: m.collection, "query": {"_id": 1}, "update": {"$inc": {"score": 1}}, "new": True})
    else:
        guards.operation(m, verb, two=path in (SINGLE, VECTOR))
    control = m.steps.pop()
    require(not control.sequence, "simple body command only")
    if path in (UUID, BULK):
        rule = "declaration.guard_type"
        supported = "identity." + verb.lower()
    else:
        rule = "declaration.statement_type"
        supported = "declaration.modify_id" if verb == "findAndModify" else "statement.assigned"
    for value in wrong:
        bad = with_value(control.request, path, value)
        m.steps.append(Step((*WIRE, rule), bad, failure(None)))
        m.steps.extend(initial)
    m.steps.append(replace(control, request=with_value(control.request, path, correct),
                           rules=(*control.rules, supported)))
    if verb == "collMod":
        # The valid change requires positive scores. The write is an item error.
        m.issue({"insert": m.collection, "documents": [{"_id": 8, "score": -1}]})
    if verb == "renameCollection":
        absent = Model(name, before, m.database)
        guards.describe(absent)
        m.steps.extend(absent.steps)
    guards.inspect(m)
    return m.finish()


def independent(plan, index):
    # The second operation must establish the UUID before any bound command.
    return index > 2


def histories(*, driver):
    for verb, path in subjects():
        plan = history(verb, path, driver=driver)
        yield monitored(plan, "client.declared_identity") if driver else plan
