"""Remove ready ordinary indexes while retaining the identifier and rows."""

from copy import deepcopy
from dataclasses import replace

from . import catalog, owner_indexes, owners, partitions, replica, routing
from .model import Model
from .terms import History, OneOf, SourceReview, Step, ok, require


SUITE = "index-removal"
DROP, CALL = "owner_index.drop", "client.owner_drop"
RANK, LABEL = owner_indexes.RANK, owner_indexes.LABEL
INDEXES = (RANK, LABEL)
SELECTIONS = {"name": RANK.name, "pattern": {"rank": 1}, "one": [LABEL.name], "both": [LABEL.name, RANK.name],
              "all": "*", "missing": [RANK.name, "missing"], "primary": "_id_",
              "star": ["*", "missing"], "last": ["missing", "*"], "restart": {"label": 1}}
MIXED = "catalog.drop_star_array"
EFFECT = "catalog.wildcard_effect"
AGREEMENT = "wildcard_drop"


def audit_wildcard(m, start, removed):
    """Freeze the two possible interpretations before sending the array.

    All owners and the router must agree with the command. The scalar
    control supplies only the expected catalog, never a second deletion.
    """
    for offset, alternate in enumerate((ok(), *removed)):
        step = m.steps[start + offset]
        require(step.command == ("listIndexes" if offset else "dropIndexes"), "drop and catalogs")
        rules = (*[rule for rule in step.rules if rule != MIXED], EFFECT)
        outcome = OneOf((step.expect, alternate), agreement=AGREEMENT)
        m.steps[start + offset] = replace(step, rules=rules, expect=outcome, review=SourceReview(MIXED, step.expect))


def standalone():
    for case, selector in SELECTIONS.items():
        if case == "restart":
            continue
        m = Model("index_removal_" + case, "items", "catalog_remove_" + case)
        c = m.collection
        m.issue({"create": c})
        m.issue({"insert": c, "documents": [partitions.row(k) for k in (1, 2)]})
        m.issue({"createIndexes": c, "indexes": [i.specification() for i in INDEXES]})
        m.issue({"listIndexes": c})
        start = len(m.steps)
        m.issue({"dropIndexes": c, "index": selector})
        m.issue({"listIndexes": c})
        if MIXED in m.steps[start].rules:
            control = deepcopy(m)
            control.issue({"dropIndexes": c, "index": "*"})
            control.issue({"listIndexes": c})
            audit_wildcard(m, start, [control.steps[-1].expect])
        m.issue({"find": c, "sort": {"_id": 1}})
        yield m.finish()


def program(case):
    require(case in SELECTIONS, "one ready-index selection")
    name = "owner_drop_" + case
    m = Model(name, "items", "route_" + name)
    intervals = partitions.prepare(m, equality=True)
    create = {"createIndexes": m.collection, "indexes": [i.specification() for i in INDEXES], "$db": m.database}
    report = owner_indexes.reports(dict.fromkeys(owner_indexes.MEMBERS, 1), dict.fromkeys(owner_indexes.MEMBERS, 3))
    m.steps.append(Step((*routing.WIRE, owner_indexes.BUILD, owner_indexes.REPORT), create, report))
    owner_indexes.inspect(m, INDEXES)
    ready = {**catalog.primary(), **{i.name: i.specification() for i in INDEXES}}
    selector = SELECTIONS[case]
    rules = set()
    after, result = catalog.remove_indexes(ready, selector, rules)
    command = {"dropIndexes": m.collection, "index": selector, "$db": m.database}
    start = len(m.steps)
    m.steps.append(Step((*routing.WIRE, DROP, *sorted(rules)), command, result))
    remaining = tuple(i for i in INDEXES if i.name in after)
    owner_indexes.inspect(m, remaining)
    if MIXED in rules:
        control = Model(name, m.collection, m.database)
        owner_indexes.inspect(control, ())
        audit_wildcard(m, start, [step.expect for step in control.steps if step.command == "listIndexes"])
    if case == "restart":
        for step in owners.reopen():
            m.steps.append(replace(step, preserve=("partitionId",) if step.reopen_before else ()))
        owner_indexes.inspect(m, remaining)
    partitions.catalog(m, intervals)
    partitions.resident(m, intervals)
    partitions.issue(m, {"find": m.collection, "sort": {"_id": 1}}, merge=True)
    return History(name, m.finish().steps, replica.SHARDS)


def histories():
    return [program(case) for case in SELECTIONS if case != "restart"]


def recovery():
    return program("restart")


def client():
    c, db, calls = owner_indexes.setup_client("owner_drop_client")
    for selector in (RANK.name, "*"):
        c.remove(selector)
        c.indexes()
    calls.extend(owners.in_database(c.calls, db, CALL))
    c.calls.clear()
    c.find({}, sort={"_id": 1})
    calls.extend(owners.in_database(c.calls, db))
    return replace(c.finish(), profile=replica.SHARDS, steps=tuple(calls))
