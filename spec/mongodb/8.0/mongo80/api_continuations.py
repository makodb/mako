"""Stable API v1 membership and exact parameter equality through completion."""

from dataclasses import replace
from itertools import product

from . import admission, stable, transactions
from .sessions import Sessions
from .terms import OneOf, Step, fail, ok, require

SUITE = "api-continuations"
COMMANDS = "api-commands"


def settings():
    """Absence is distinct from false on a continuation, even at its default."""
    yield {}
    for strict, deprecated in product((None, True, False), repeat=2):
        flags = {"apiStrict": strict, "apiDeprecationErrors": deprecated}
        yield {**stable.V1, **{k: v for k, v in flags.items() if v is not None}}


def tagged(step, params, rule="api.v1"):
    require(not set(step.request).intersection(stable.API_KEYS), "already versioned request")
    return replace(step, rules=(*step.rules, rule), request={**step.request, **params})


def cursor(first, later, catalog, label):
    m = stable.Versioned("pair_" + label, catalog)
    c = m.collection
    m.issue({"insert": c, "documents": [{"_id": 1}, {"_id": 2}]})
    handle = m.issue({"find": c, "sort": {"_id": 1}, "batchSize": 1}, first)
    m.issue({"getMore": handle, "collection": c}, later)
    if first != later:
        m.release(handle)
    return m.finish()


def mismatch(command, params):
    return Step((*admission.WIRE, "api.txn_mismatch"), {**command, **params}, stable.error("api.cursor"))


def transaction(first, later, commit, label):
    m = transactions.Transactions("api_" + ("commit_" if commit else "abort_") + label)
    c = m.name
    m.issue({"insert": c, "documents": [{"_id": 0}]})
    session = m.session()
    m.begin(session)
    m.issue({"insert": c, "documents": [{"_id": 1}]}, session)
    m.steps[-1] = tagged(m.steps[-1], first, "api.txn")
    stmt = {"insert": c, "documents": [{"_id": 2}]}
    if first == later:
        m.issue(stmt, session)
        m.steps[-1] = tagged(m.steps[-1], later, "api.txn")
        m.end(session, commit)
        m.steps[-1] = tagged(m.steps[-1], later, "api.txn")
    else:
        tx = m.pending[session].fields(session)
        stop = "commitTransaction" if commit else "abortTransaction"
        m.steps.append(mismatch({**stmt, **tx, "$db": "contract"}, later))
        m.steps.append(mismatch({stop: 1, **tx, "$db": "admin"}, later))
        # The published test attempts an abort without asserting the
        # result. Bound it to an accepted abort or an already absent
        # transaction, then read every row outside the transaction.
        m.end(session, False)
        end = m.steps[-1]
        m.steps[-1] = replace(end, rules=(*admission.WIRE, "api.txn_cleanup"),
                              request={**end.request, **first}, expect=OneOf((ok(), fail(251))))
    m.issue(transactions.read(c))
    return m.finish()


def histories(catalog):
    for (i, first), (j, later) in product(enumerate(settings()), repeat=2):
        label = f"{i}_{j}"
        yield cursor(first, later, catalog, label)
        for commit in (True, False):
            yield transaction(first, later, commit, label)


def strict_catalog(catalog):
    api = stable.Versioned("catalog", catalog, database="catalog_strict_v1")
    c = api.collection
    listing = {"listCollections": 1, "filter": {"name": c}, "nameOnly": True}
    databases = {"listDatabases": 1, "filter": {"name": api.model.database}, "nameOnly": True}
    api.issue({"ping": 1})
    api.issue({"create": c})
    api.issue({"insert": c, "documents": [{"_id": 1, "v": 10}, {"_id": 2, "v": 20}]})
    api.issue(listing)
    api.issue(databases)
    api.issue({"createIndexes": c, "indexes": [{"name": "by_value", "key": {"v": -1}}]})
    api.issue({"listIndexes": c})
    api.issue({"collMod": c, "index": {"name": "by_value", "hidden": True}})
    api.issue({"listIndexes": c})
    api.issue({"dropIndexes": c, "index": "by_value"})
    api.issue({"listIndexes": c})
    api.issue({"findAndModify": c, "query": {"_id": 1}, "update": {"$inc": {"v": 1}}, "new": True})
    api.issue({"count": c, "query": {"v": {"$gte": 11}}})
    api.issue({"delete": c, "deletes": [{"q": {"_id": 2}, "limit": 1}]})
    api.issue({"aggregate": c, "pipeline": [{"$match": {"v": 11}}], "cursor": {}})
    api.issue({"drop": c})
    api.issue(listing)
    api.issue({"create": c})
    api.issue({"insert": c, "documents": [{"_id": 3}]})
    api.issue({"dropDatabase": 1})
    api.issue(databases)
    return api.finish()


def strict_sessions():
    a = Sessions("stable")
    ids = [a.start(), a.start()]
    for name in ("refreshSessions", "endSessions"):
        a.manage(name, *ids)
        a.model.steps[-1] = tagged(a.model.steps[-1], stable.STRICT)
    return a.finish()


def paired(plan, allowed):
    """Use the same state for API rejection, concern rejection and the normal command."""
    result = []
    for i, step in enumerate(plan.steps):
        if "wc.unsupported" in step.rules and step.command not in allowed:
            control = plan.steps[i + 1]
            require(step.command == control.command, "paired version check needs the original command")
            result.append(admission.strict(control.request))
        result.append(step)
    return replace(plan, steps=tuple(result))
