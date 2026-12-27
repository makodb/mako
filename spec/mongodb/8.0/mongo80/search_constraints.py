"""Change one search stage after a UUID-bound private service control."""

from dataclasses import replace

from . import search_service as service
from .operator_trials import Subject, WIRE, population, reject
from .placement import cursor
from .terms import Bind, Contains, Long, Step


TEXT = {"$search": service.QUERY}
SUMMARY = {"$searchMeta": service.QUERY}
QUERY = {**service.NEAREST, "index": "near", "numCandidates": 50, "filter": {"color": "red"}}
VECTOR = {"$vectorSearch": QUERY}
INDEX = {"$listSearchIndexes": {"name": service.WORD["name"]}}


def control(db, coll, stage):
    ns = db + "." + coll
    base = {"collectionUUID": service.UUID, "$db": db}

    def batch(rows, handle=Long(0), **extra):
        return {"ok": 1.0, "cursor": {"id": handle, "ns": ns, "nextBatch": rows}, **extra}

    if stage == INDEX:
        request = Contains({"manageSearchIndex": coll, **base, "userCommand": Contains(stage)})
        rows = service.LISTED[:1]
        result = {"ok": 1.0, "cursor": {"id": Long(0), "ns": ns, "firstBatch": rows}}
        return "limits.index_name", rows, [(request, result)]
    if stage == VECTOR:
        request = Contains({"vectorSearch": coll, **base, **QUERY})
        return "searchpeer.vector", [service.DOCS[2]], [(request, batch(service.SCORED))]
    request = Contains({"search": coll, **base, "query": service.QUERY})
    if stage == SUMMARY:
        result = batch([], vars={"SEARCH_META": service.META})
        return "searchpeer.summary", [service.META], [(request, result)]
    handle = Long(117)
    more = Contains({"getMore": handle, "collection": coll, "$db": db})
    script = [(request, batch(service.HITS[:1], handle)), (more, batch(service.HITS[1:]))]
    return "searchpeer.query", [service.DOCS[2], service.DOCS[0]], script


def variations():
    yield INDEX, "selectors", [{"$listSearchIndexes": service.WORD}], "searchpeer.invalid", 72
    for stage, code in ((TEXT, 40600), (SUMMARY, None), (VECTOR, 40600)):
        yield stage, "facet", [{"$facet": {"branch": [stage]}}], "limits.search_facet", code
    for stage in (TEXT, VECTOR):
        yield stage, "late", [{"$match": {}}, stage], "searchpeer.placement", 40602
    yield TEXT, "vector", [VECTOR, TEXT], "searchpeer.placement", 40602
    yield VECTOR, "text", [TEXT, VECTOR], "searchpeer.placement", 40602
    yield VECTOR, "negative", [{"$vectorSearch": {**QUERY, "limit": -1}}], "searchpeer.placement", 7912700
    yield VECTOR, "metadata", [VECTOR, {"$project": {"meta": "$$SEARCH_META"}}], "searchpeer.placement", 6347902
    yield VECTOR, "lookup", None, "searchpeer.placement", 51047


def cases(*, driver):
    for stage, label, bad, rule, code in variations():
        target = Subject("pipeline", next(iter(stage)), label)
        m = population(target, service.DOCS, driver=driver)
        coll, db = m.collection, m.database
        catalog = {"listCollections": 1, "filter": {"name": coll}, "$db": db}
        uuid = Bind(service.UUID.name, service.UUID.kind)
        definition = Contains({"name": coll, "type": "collection", "info": Contains({"uuid": uuid})})
        setup = Step((*WIRE, "limits.search_uuid"), catalog, cursor([definition], db + ".$cmd.listCollections"))
        success, rows, script = control(db, coll, stage)
        cmd = {"aggregate": coll, "pipeline": [stage], "cursor": {}, "$db": db}
        m.steps.append(service.Exchange((*WIRE, success), cmd, cursor(rows, db + "." + coll), peer=tuple(script)))
        if bad is None:
            bad = [{"$lookup": {"from": coll, "pipeline": [stage], "as": "hits"}}]
        plan = reject(m, target, {**cmd, "pipeline": bad}, (rule,), code)
        yield replace(plan, profile=service.PROFILE, steps=(plan.steps[0], setup, *plan.steps[1:]))
