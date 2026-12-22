"""Collection identity, catalog changes, terminal batches and ambient state."""

from dataclasses import replace

from . import replica, streams, watch_changes, watch_programs, watch_scope
from .catalog_client import CatalogClient
from .client import Call, Client, event
from .terms import Bind, Contains, Elements, IfPresent, Kind, Long, OneOf, Ref, ok, require


INDEX = {"": (6, 20, 21), watch_changes.EXPANDED: tuple(range(2, 9))}
CLEAN = "client.watch_cleanup"
CATALOG = "client.watch_catalog"
RENAME = "client.watch_rename"
NOTICE = "client.watch_ddl"
INVALIDATE = "client.watch_invalidate"
SHARD = "client.watch_shard"
SHARD_EVENT = "client.watch_shard_event"
RULES = frozenset((CLEAN, CATALOG, RENAME, NOTICE, INVALIDATE, SHARD, SHARD_EVENT))
OTHER = ("foo", "collection1")
DB = "database0"
COLL = watch_changes.COLL
GLOBAL = watch_changes.GLOBAL
ITERATE = "iterateUntilDocumentOrError"
ORIGINAL = Ref("original", Kind.UUID)
TARGET = Ref("target", Kind.UUID)


def ns(name):
    return {"db": "contract", "coll": name}


def record(c, api, command, **kwargs):
    CatalogClient.record(c, api, CATALOG, command, **kwargs)


def lookup(c, name, identity=None, *, new=False, view=None):
    opts = {"filter": {"name": name}, "nameOnly": False}
    rows = []
    if identity:
        uid = Bind(identity.name, identity.kind, fresh=True) if new else identity
        rows = [Contains({"name": name, "type": "collection", "info": Contains({"uuid": uid})})]
    if view:
        rows = [Contains({"name": name, "type": "view", "options": Contains({"viewOn": view})})]
    record(c, "database_find_collections_with_opts", {"listCollections": 1, **opts}, args={"opts": opts}, rows=rows)


def cleanup(c, target):
    native = OneOf((Contains({"success": True}, ("error",)),
                    Contains({"success": False, "error": Contains({"code": 26, "domain": "server",
                                                                   "message": Kind.NONEMPTY})})))
    request = {"api": "mongoc_collection_drop_with_opts", "collection": target, "observeCleanup": True}
    result = Contains({"native": native, "events": [event({"drop": target})]}, ("success", "error"))
    c.calls.append(Call((CLEAN, "client.monitor"), "drop", request, result))


def rename(c, target, drop, owner, docs):
    request = {"api": "mongoc_collection_rename_with_opts", "collection": c.collection,
               "newName": target, "dropTarget": drop}
    rules = (RENAME, "client.monitor")
    if owner == GLOBAL:
        request["clientSlot"] = 1
        rules += (watch_scope.ACTOR,)
    command = {"renameCollection": "contract." + c.collection, "to": "contract." + target}
    if drop:
        command["dropTarget"] = True
    started = [{**event(command, () if drop else ("dropTarget",)), "database": "admin"},
               event({"find": target, "filter": {}})]
    result = Contains({"success": True, "name": target, "events": started, "rows": docs}, ("error",))
    c.calls.append(Call(rules, "renameCollection", request, result))


def notice(operation, name, *, expanded=False, uid=ORIGINAL, **details):
    fields = {"operationType": operation, "_id": Kind.TOKEN, "clusterTime": Kind.LOGICAL_TIME,
              "wallTime": Kind.WALL_TIME, **details}
    absent = ["documentKey", "updateDescription", "fullDocument", "lsid", "txnNumber"]
    if name:
        fields["ns"] = ns(name)
    else:
        absent.append("ns")
    if expanded and uid:
        # The manual lists this field on rename. The driver's list of
        # event types does not include rename. Enforce identity if present.
        fields["collectionUUID"] = IfPresent(uid) if operation == "rename" else uid
    else:
        absent.append("collectionUUID")
    if not expanded:
        absent.append("operationDescription")
    return Contains(fields, tuple(absent))


def deliver(c, expected, i, terminal):
    last = expected.fields["operationType"] == "invalidate"
    request = {"iterateWatch": True}
    result = {}
    if terminal:
        request.update(watchUntilInvalidation=True, observeResume=True)
    if last:
        batch = {"id": c.cursor, "ns": c.ns, "postBatchResumeToken": Kind.TOKEN}
        result.update(previousBatches=Elements(Contains(batch)),
                      terminalBatch=Contains({**batch, "id": Long(0)}), received=i + 1)
    c.stream("change_stream_next", INVALIDATE if last else NOTICE, request=request, event=expected,
             continuations=Elements(c.continuation(c.cursor), minimum=int(i == 0)), **result)
    c.status()


def stop(c, terminal):
    if terminal:
        c.stream("change_stream_next", INVALIDATE, success=False, absent=("event",))
        c.status()
        c.stream("change_stream_destroy", INVALIDATE)
    else:
        kill = c.command({"killCursors": c.source, "cursors": [c.cursor], "lsid": {"id": c.lsid}})
        c.stream("change_stream_destroy", "client.stream_close", commands=[kill])


def routed(row):
    source = "shardedCollection"
    key = {"_id": 1}
    require(row["steps"] == [
        {"actor": "shardedDb", "name": "dropCollection", "arguments": {"collection": source}},
        {"actor": "shardedDb", "name": "createCollection", "arguments": {"collection": source}},
        {"actor": source, "name": "createChangeStream", "arguments": {"pipeline": [], "showExpandedEvents": True}},
        {"actor": "adminDb", "name": "runCommand", "arguments": {"commandName": "shardCollection",
         "command": {"shardCollection": "shardedDb." + source, "key": key}}},
        {"actor": "changeStream0", "name": ITERATE, "arguments": {}},
    ] and row["steps"][2]["arguments"]["showExpandedEvents"] is True
      and type(row["steps"][3]["arguments"]["command"]["key"]["_id"]) is int,
      "one collection sharded by ascending _id on the router")
    c = watch_programs.Program(row, seed_collection=False)
    # The unrelated initialData namespace is in its own database.
    seed = c.collection + "_seed"
    initial = {"api": "mongoc_database_create_collection", "database": "contract_seed", "collection": seed}
    observed = {**event({"create": seed}), "database": initial["database"]}
    c.calls.append(Call((SHARD, "client.monitor"), "create", initial,
                        Contains({"success": True, "name": seed, "events": [observed]}, ("error",))))
    c.offsets.append(len(c.calls))
    cleanup(c, c.collection)
    c.offsets.append(len(c.calls))
    record(c, "database_create_collection", {"create": c.collection},
           args={"collection": c.collection}, name=c.collection)
    watch_scope.opening(c, [], "collection", expanded=True)
    step = c.calls[c.offsets[-1]]
    c.calls[c.offsets[-1]] = replace(step, rules=(*step.rules, SHARD))
    c.offsets.append(len(c.calls))
    command = {"shardCollection": c.ns, "key": key}
    req = {"api": "mongoc_database_command_with_opts", "database": "admin",
           "collection": c.collection, "command": command}
    start = {**event(command), "database": "admin"}
    c.calls.append(Call((SHARD, "client.monitor"), "shardCollection", req,
                        Contains({"success": True, "reply": ok(), "events": [start]}, ("error",))))
    lookup(c, c.collection, ORIGINAL, new=True)
    c.offsets.append(len(c.calls))
    description = Contains({"shardKey": key, "unique": False, "presplitHashedZones": False})
    expected = notice("shardCollection", c.collection, expanded=True, operationDescription=description)
    c.stream("change_stream_next", SHARD_EVENT, request={"iterateWatch": True}, event=expected,
             continuations=Elements(c.continuation(c.cursor), minimum=1))
    c.status()
    stop(c, False)
    return replace(Client.finish(c), profile=replica.ROUTER), c.offsets


def compile_program(row):
    require(set(row) == {"suite", "testIndex", "steps"} and type(row["testIndex"]) is int
            and row["testIndex"] in INDEX.get(row["suite"], ()), "published catalog watch")
    if row["suite"] == watch_changes.EXPANDED and row["testIndex"] == 8:
        return routed(row)
    c = watch_programs.Program(row)
    if any(s["actor"] == GLOBAL for s in row["steps"]):
        watch_scope.writer(c)
    lookup(c, c.collection, ORIGINAL, new=True)
    target = c.collection + "_target"
    view = expanded = None
    docs = []
    queue = []
    ready = terminal = moved = False
    reads = 0
    indexes = {}
    for step in row["steps"]:
        require(set(step) == {"name", "actor", "arguments"}, "known catalog operation fields")
        name, actor, args = (step[k] for k in ("name", "actor", "arguments"))
        if name == ITERATE:
            require(actor == "changeStream0" and not args and reads < len(queue), "consume a catalog entry")
            c.offsets.append(len(c.calls))
            deliver(c, queue[reads], reads, terminal)
            reads += 1
            continue
        require(not reads and not terminal, "DDL before delivery")
        if name == "createChangeStream":
            require(actor in (DB, COLL) and set(args) <= {"pipeline", "showExpandedEvents"}
                    and args["pipeline"] in ([], watch_scope.EXCLUDE_CREATE)
                    and args.get("showExpandedEvents", True) is True, "catalog pipeline")
            expanded = args.get("showExpandedEvents")
            watch_scope.opening(c, args["pipeline"], watch_scope.SCOPES[actor], expanded=expanded)
            continue
        if name == "insertOne":
            require(c.opened and expanded and actor == COLL and not docs, "one expanded insert")
            doc = watch_scope.generated(c, ns(c.collection), args, 0, external=False)
            docs.append(doc)
            change = streams.Change("insert", doc["_id"], None, doc)
            expected = streams.event(change, ns(c.collection), Kind.TOKEN, Kind.LOGICAL_TIME)
            queue.append(replace(expected, fields={**expected.fields, "collectionUUID": ORIGINAL,
                                                   "ns": ns(c.collection)},
                                 absent=tuple(k for k in expected.absent if k != "collectionUUID")))
            continue
        c.offsets.append(len(c.calls))
        if name == "dropCollection":
            require(actor == DB and set(args) == {"collection"} and args["collection"] in (COLL, *OTHER),
                    "drop named collection")
            if args["collection"] == COLL:
                require(c.opened and c.ns == "contract." + c.collection, "drop watched collection")
                record(c, "collection_drop_with_opts", {"drop": c.collection})
                queue.append(notice("drop", c.collection))
                terminal = True
            else:
                require(not ready, "clean destination before creation")
                cleanup(c, target)
        elif name == "createCollection":
            require(actor == DB and set(args) <= {"collection", "viewOn"} and args["collection"] == "foo"
                    and not ready and args.get("viewOn", "testName") == "testName", "create target or view")
            view = c.collection + "_view_source" if "viewOn" in args else None
            opts = {"viewOn": view} if view else {}
            record(c, "database_create_collection", {"create": target, **opts},
                   args={"collection": target, "opts": opts}, name=target)
            lookup(c, target, None if view else TARGET, new=True, view=view)
            ready = True
            if c.opened:
                require(expanded and c.db == "contract" and type(c.ns) is Ref, "expanded database watch")
                queue.append(notice("create", target, expanded=True, uid=None if view else TARGET,
                                    nsType=IfPresent("view" if view else "collection")))
        elif name == "rename":
            require(c.opened and actor in (COLL, GLOBAL) and set(args) <= {"to", "dropTarget"}
                    and args["to"] in OTHER and args.get("dropTarget", False) is ready,
                    "rename to clean destination or replace existing target")
            rename(c, target, ready, actor, docs)
            extra = {"operationDescription": {"to": ns(target), "dropTarget": TARGET}} if expanded else {}
            queue.append(notice("rename", c.collection, expanded=expanded, to=ns(target), **extra))
            terminal = moved = True
        elif name == "createIndex":
            require(actor == COLL and set(args) == {"keys", "name"} and args["keys"] == {"x": 1}
                    and args["name"] in ("x_1", "x_2"), "published index build")
            spec = {"key": args["keys"], "name": args["name"]}
            indexes[args["name"]] = spec
            models = [{"keys": args["keys"], "options": {"name": args["name"]}}]
            record(c, "collection_create_indexes_with_opts", {"createIndexes": c.collection, "indexes": [spec]},
                   args={"models": models}, reply=ok())
            if c.opened:
                require(expanded, "expanded builds")
                queue.append(notice("createIndexes", c.collection, expanded=True,
                                    operationDescription=Contains({"indexes": [Contains(spec)]})))
        elif name == "dropIndex":
            require(c.opened and expanded and actor == COLL and set(args) == {"name"}
                    and args["name"] in indexes, "drop existing index")
            record(c, "collection_drop_index_with_opts", {"dropIndexes": c.collection, "index": args["name"]},
                   args={"index": args["name"]})
            spec = indexes.pop(args["name"])
            queue.append(notice("dropIndexes", c.collection, expanded=True,
                                operationDescription=Contains({"indexes": [Contains(spec)]})))
        else:
            require(c.opened and expanded and actor == DB and name == "runCommand"
                    and args == {"command": {"collMod": COLL}, "commandName": "collMod"}, "published collMod")
            cmd = {"collMod": c.collection}
            record(c, "database_command_with_opts", cmd, args={"database": "contract", "command": cmd}, reply=ok())
            queue.append(notice("modify", c.collection, expanded=True))
        if terminal:
            queue.append(notice("invalidate", None))
    require(c.opened and reads, "open watch and receive change")
    if terminal and reads == len(queue) - 1:
        # A separate closure probe follows the published prefix.
        deliver(c, queue[-1], reads, terminal)
        reads += 1
    require(reads == len(queue), "all queued changes consumed")
    stop(c, terminal)
    lookup(c, c.collection, None if terminal else ORIGINAL)
    if moved:
        lookup(c, target, ORIGINAL)
    elif ready:
        lookup(c, target, None if view else TARGET, view=view)
    return replace(Client.finish(c), profile="replica"), c.offsets
