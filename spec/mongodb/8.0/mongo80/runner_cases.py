"""Published unified-runner cases with explicit operation and event boundaries."""

from dataclasses import dataclass, replace

from . import apm, crud_programs, cursor_client, monitored_reads, query, selection_logs, stable_client
from .client import Client, ClientHistory
from .terms import Bind, Contains, IfPresent, Kind, Long, Number, Ref, ok, require


EXTRA = "expectedEventsForClient-ignoreExtraEvents"
TYPE = "expectedEventsForClient-eventType"
CMAP = "entity-client-cmap-events"
IDLE = "assertNumberConnectionsCheckedOut"
NO_CHECKOUT = "client.runner_empty_pool"
IGNORE = "ignoreResultAndError"
STORE = "entity-client-storeEventsAsEntities"
DISTINCT = "distinct-comment"
CURSOR = "entity-find-cursor"
FAILED = "poc-command-monitoring"
ITERATE = "client.runner_cursor"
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


def cursor():
    """Prime the cursor, return its saved first row, then close before exhaustion."""
    c = cursor_client.ExplicitCursor("runner_find_cursor")
    rows = [{"_id": i} for i in range(1, 6)]
    seed = create(c, DATABASE, rows)
    namespace = DATABASE + "." + c.collection
    handle = Ref("runnerCursor", Kind.LIVE_CURSOR)
    args = {"database": DATABASE, "collection": c.collection, "filter": {},
            "opts": {"batchSize": 2}, "keepCursor": True}
    c.record("collection_find_with_opts", ITERATE, {"success": True}, args=args)

    def watched(api, command, result, reply, position):
        event = {"name": next(iter(command)), "database": DATABASE, "command": Contains(command)}
        c.record(api, ITERATE, result, started=event)
        c.calls.append(apm.observe(stable_client.annotate(c.calls.pop(), None), position, reply))

    first = Contains({"id": Bind(handle.name, handle.kind), "ns": namespace, "firstBatch": rows[:2]})
    watched("cursor_next", {"find": c.collection, "filter": {}, "batchSize": Number(2, True)},
            {"advanced": True, "row": rows[0]}, ok(cursor=first), 1)
    c.record("cursor_current", ITERATE, {"row": rows[0]})
    c.record("cursor_next", ITERATE, {"advanced": True, "row": rows[1]})
    second = Contains({"id": handle, "ns": namespace, "nextBatch": rows[2:4]})
    watched("cursor_next", {"getMore": handle, "collection": c.collection, "batchSize": Long(2)},
            {"advanced": True, "row": rows[2]}, ok(cursor=second), 2)
    watched("cursor_destroy", {"killCursors": c.collection, "cursors": [handle]}, {},
            ok(cursorsKilled=IfPresent([handle])), 3)
    return Program("driver-" + c.name, (seed, *apm.start(), *c.calls, apm.registration(apm.INSTALL, clear=True)))


def rejected_find():
    c = Client("runner_rejected_find")
    db = "command-monitoring-tests"
    seed = create(c, db, [{"_id": i, "x": 11 * i} for i in range(1, 6)])
    monitored_reads.malformed(c, {"filter": {"$or": True}}, 1, ("client.runner_failed_find",), database=db)
    return Program("driver-" + c.name, (seed, *apm.start(), *c.calls, apm.registration(apm.INSTALL, clear=True)))


def idle_pool():
    steps = tuple(selection_logs.local(api, NO_CHECKOUT) for api in ("new_with_error", "destroy"))
    return selection_logs.Selection("driver-runner_idle_pool", steps)


def histories():
    return [inserts(*key) for key in INSERTS] + [distinct(0), distinct(1), stored(), cursor(), rejected_find(),
                                                 idle_pool()]
