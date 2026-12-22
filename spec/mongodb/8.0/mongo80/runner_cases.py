"""Published unified-runner cases with explicit operation and event boundaries."""

from dataclasses import dataclass, replace

from . import apm, crud_programs, query, stable_client
from .client import Client, ClientHistory
from .terms import Bind, Contains, Kind, Long, Ref, ok, require


EXTRA = "expectedEventsForClient-ignoreExtraEvents"
TYPE = "expectedEventsForClient-eventType"
CMAP = "entity-client-cmap-events"
IGNORE = "ignoreResultAndError"
STORE = "entity-client-storeEventsAsEntities"
DISTINCT = "distinct-comment"
EVENTS = "client.runner_commands"
SKIP = "client.runner_ignore"
SAVED = "client.runner_store"
COMMENT = "client.runner_distinct"
DATABASE = "database0Name"
ENTITY = "client0_events"
TYPES = ("CommandStartedEvent", "CommandSucceededEvent", "CommandFailedEvent")
INSERTS = {(EXTRA, 0): (1,), (EXTRA, 1): (2, 3), (EXTRA, 2): (4,),
           (TYPE, 0): (1,), (TYPE, 1): (1,), (CMAP, 0): (None,), (IGNORE, 0): (1, 1)}
COMMENTS = ({"key": "value"}, "comment")


@dataclass(frozen=True)
class Program(ClientHistory):
    event_limit: int | None = None
    store: str | None = None
    event_types: tuple[str, ...] = ()


def located(c, db):
    return stable_client.annotate(crud_programs.located(c.calls.pop(), db), None)


def create(c, db, documents):
    crud_programs.seed(c, documents)
    return located(c, db)


def inserts(suite, index):
    require(type(index) is int and (suite, index) in INSERTS, "reviewed runner insert case")
    c = Client("runner_" + suite.replace("-", "_") + "_" + str(index))
    calls = [create(c, DATABASE, [])]
    limit = 1 if (suite, index) == (EXTRA, 1) else None
    for i, key in enumerate(INSERTS[suite, index]):
        if key is None:
            sent = {"_id": Bind("generated", Kind.OBJECT_ID), "x": 1}
            c.call("insert_one", {"document": {"x": 1}}, ("client.oid",),
                   [{"insert": c.collection, "documents": [sent]}],
                   reply=Contains({"insertedCount": 1, "insertedId": Ref("generated")}))
        else:
            c.insert([{"_id": key}])
        call = located(c, DATABASE)
        if suite == IGNORE and i == 1:
            # Observe submission only. Both a result and an error are permitted.
            call = replace(call, rules=(SKIP, "client.monitor"), expect=Contains({"events": call.expect.fields["events"]}))
        else:
            if limit is not None and i >= limit:
                call = replace(call, expect=replace(call.expect, fields={**call.expect.fields, "events": []}))
            call = replace(call, rules=(*call.rules, EVENTS))
        calls.append(call)
    return Program("driver-" + c.name, tuple(calls), event_limit=limit)


def distinct(index):
    require(type(index) is int and 0 <= index < len(COMMENTS), "8.0 distinct comment")
    c = Client("runner_distinct_" + str(index))
    db = "distinct-comment-tests"
    seed = create(c, db, [{"_id": i, "x": i * 11} for i in (1, 2, 3)])
    command = {"distinct": c.collection, "key": "x", "query": {}}
    opts = {"comment": COMMENTS[index]}
    values = query.distinct(c.data.values(), command["key"], None, set())
    c.call("read_command_with_opts", {"command": command, "opts": opts}, (COMMENT,),
           [{**command, **opts}], reply=ok(values=values))
    return Program("driver-" + c.name, (seed, located(c, db)))


def stored():
    c = Client("runner_stored")
    db = "test"
    seed = create(c, db, [{"_id": 1, "x": 11}])
    c.find({})
    find = located(c, db)
    cursor = Contains({"id": Long(0), "ns": db + "." + c.collection, "firstBatch": find.expect.fields["rows"]})
    call = apm.observe(find, 1, ok(cursor=cursor), rules=(SAVED,))
    copies = []
    for phase in ("started", "succeeded"):
        prefix = "mongoc_apm_command_" + phase + "_get_"
        copies.append({"phase": phase, "calls": Contains({prefix + "request_id": Ref("request1"),
                                                          prefix + "command_name": "find"})})
    fields = {**call.expect.fields, "eventEntities": {ENTITY: copies}}
    call = replace(call, expect=replace(call.expect, fields=fields))
    return Program("driver-" + c.name, (seed, *apm.start(), call, apm.registration(apm.INSTALL, clear=True)),
                   store=ENTITY, event_types=TYPES)


def histories():
    return [inserts(*key) for key in INSERTS] + [distinct(0), distinct(1), stored()]
