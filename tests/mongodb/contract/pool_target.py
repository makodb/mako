"""Collect public pool callbacks with a pinned, isolated PyMongo observer."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import socket
import sys
import threading

from mongo80 import pool_events as model, pool_supplement as extra
from mongo80.terms import Violation
import pool_relay
import sources


def prepare(offline):
    # Import the Python modules directly from verified zip files. Native
    # extensions, site packages and a mutable installed copy are unnecessary.
    wheels = sources.ORIGINS["poolObserver"]
    paths = [str(sources.obtain(sources.CACHE / "pool-events" / Path(w["url"]).name,
                                w["url"], w["sha256"], offline)) for w in wheels]
    sys.path[:0] = paths
    try:
        import pymongo
        import bson
        import dns
        for module, path in ((pymongo, paths[0]), (bson, paths[0]), (dns, paths[1])):
            if not module.__file__.startswith(path + "/"):
                raise ValueError("unexpected pool driver import")
        if (pymongo.has_c() or bson.has_c() or pymongo.version != wheels[0]["version"]
                or dns.__version__ != wheels[1]["version"]):
            raise ValueError("expected the pinned pure Python observer")
    except ImportError as error:
        raise ValueError("pool-events requires the container's Python 3.12 runtime") from error
    finally:
        del sys.path[:len(paths)]
    return [{"version": w["version"], "sha256": w["sha256"]} for w in wheels]


class Recording:
    def __init__(self, *, capture_inserts=False):
        self.changed = threading.Condition()
        self.cmap = []
        self.commands = []
        self.changes = []
        self.timed_out = False
        self.active = None
        self.during = False
        self.borrowed = 0
        self.capture_inserts = capture_inserts

    def wait(self, predicate, description):
        with self.changed:
            if not self.changed.wait_for(predicate, timeout=10):
                raise Violation(f"missing {description} before pool deadline")

    def connection(self, name, event):
        with self.changed:
            fields = {}
            if name == "poolClearedEvent":
                fields["interruptInUseConnections"] = event.interrupt_connections
                if event.interrupt_connections and self.active is not None:
                    self.during = True
            elif name.startswith("connection"):
                fields["id"] = event.connection_id
            if name == extra.TAKE:
                self.borrowed += 1
            elif name == extra.GIVE:
                self.borrowed -= 1
            self.cmap.append({name: fields})
            self.changed.notify_all()

    def command(self, phase, event):
        with self.changed:
            if event.command_name in ("find", "update"):
                self.active = event.request_id if phase == "Started" else None
            fields = {"commandName": event.command_name}
            if self.capture_inserts and phase == "Started" and event.command_name == "insert":
                fields["command"] = {k: event.command[k] for k in ("insert", "documents") if k in event.command}
            self.commands.append({"command" + phase + "Event": fields})
            self.changed.notify_all()

    def events(self, *names):
        return [e for e in self.cmap if next(iter(e)) in names]


def listeners(log):
    from pymongo import monitoring
    from pymongo.errors import NetworkTimeout

    class Pool(monitoring.ConnectionPoolListener):
        def pool_ready(self, event):
            log.connection("poolReadyEvent", event)

        def pool_cleared(self, event):
            log.connection("poolClearedEvent", event)

        def connection_closed(self, event):
            log.connection("connectionClosedEvent", event)

        def connection_ready(self, event):
            log.connection(extra.READY, event)

        def connection_checked_out(self, event):
            log.connection("connectionCheckedOutEvent", event)

        def connection_checked_in(self, event):
            log.connection("connectionCheckedInEvent", event)

        def pool_created(self, event):
            pass

        pool_closed = connection_created = pool_created
        connection_check_out_started = connection_check_out_failed = pool_created

    class Changes(monitoring.ServerListener):
        def opened(self, event):
            pass

        closed = opened

        def description_changed(self, event):
            with log.changed:
                log.changes.append(event.new_description.server_type_name)
                log.changed.notify_all()

    class Commands(monitoring.CommandListener):
        def started(self, event):
            log.command("Started", event)

        def failed(self, event):
            log.command("Failed", event)

        def succeeded(self, event):
            log.command("Succeeded", event)

    class Heartbeats(monitoring.ServerHeartbeatListener):
        def started(self, event):
            pass

        succeeded = started

        def failed(self, event):
            if isinstance(event.reply, (NetworkTimeout, socket.timeout)):
                with log.changed:
                    log.timed_out = True
                    log.changed.notify_all()

    return [Pool(), Changes(), Commands(), Heartbeats()]


def population(client, log, schedule, req):
    from pymongo.errors import PyMongoError

    result = {}
    if "pings" in req:
        log.wait(lambda: log.events("poolReadyEvent"), "initial pool readiness")
        log.wait(lambda: log.events("poolClearedEvent"), "pool clear")
        log.wait(lambda: "Unknown" in log.changes, "Unknown server")
        result["pings"] = []
        for i, command in enumerate(req["pings"]):
            if i:
                schedule.enable(False)
            try:
                reply = client[model.DATABASE].command(command)
            except PyMongoError:
                result["pings"].append(False)
            else:
                result["pings"].append(reply.get("ok") == 1)
    else:
        log.wait(lambda: log.events("poolReadyEvent"), "ready pool")
        log.wait(lambda: log.events("connectionClosedEvent"), "failed background connection")
        log.wait(lambda: log.changes, "discovery event")
    with log.changed:
        result.update(state=log.events("poolReadyEvent", "poolClearedEvent"),
                      closed=len(log.events("connectionClosedEvent")), changes=list(log.changes),
                      unknown="Unknown" in log.changes, skipped=schedule.skipped)
    return result


def interrupted(client, log, schedule, req):
    from pymongo.errors import PyMongoError

    collection = client[model.DATABASE][req["collection"]]
    if not collection.insert_one(dict(req["insert"])).acknowledged:
        raise Violation("unacknowledged pool setup")

    def application():
        if "update" in req:
            changed = collection.update_one(req["filter"], req["update"])
            return {"matched": changed.matched_count}
        return list(collection.find(req["filter"]))

    with ThreadPoolExecutor(max_workers=1) as thread:
        future = thread.submit(application)
        if not schedule.started.wait(8):
            raise Violation("application request not observed on the relay")
        schedule.enable(True)
        try:
            result = {"success": True, "result": future.result(timeout=35)}
        except PyMongoError:
            result = {"success": False}
    with log.changed:
        result.update(commands=list(log.commands), duringOperation=log.during, monitorTimeout=log.timed_out,
                      cmap=log.events("poolClearedEvent", "connectionCheckedOutEvent",
                                      "connectionCheckedInEvent", "connectionClosedEvent"))
    return result


def network(client, log, schedule, req):
    from pymongo.errors import ConnectionFailure

    collection = client[model.DATABASE][req["collection"]]
    if "discovery" in req:
        log.wait(lambda: req["discovery"] in log.changes, "initial topology")
    schedule.enable(True)
    result = {"failed": False}
    try:
        if "query" in req:
            list(collection.find(req["query"]))
        else:
            collection.insert_many([dict(d) for d in req["documents"]])
    except ConnectionFailure as error:
        result["failed"] = True
        if "discovery" in req:
            result["labels"] = [label for label in extra.LABELS if error.has_error_label(label)]
    for event in req.get("wait", []):
        if event == "Unknown":
            log.wait(lambda: "Unknown" in log.changes, "server became Unknown")
        else:
            log.wait(lambda name=event: log.events(name), event)
    if "recovery" in req:
        docs = [dict(d) for d in req["recovery"]]
        reply = collection.insert_one(docs[0]) if len(docs) == 1 else collection.insert_many(docs)
        result["recovered"] = reply.acknowledged
    with log.changed:
        if "discovery" in req:
            result["ready"] = bool(log.events("poolReadyEvent"))
        channels = [extra.CLEAR]
        if extra.GIVE in req.get("wait", []):
            channels.append(extra.GIVE)
        result["cmap"] = [next(iter(e)) for e in log.events(*channels)]
        result["commands"] = list(log.commands)
    return result


def runner(port, req):
    from pymongo import MongoClient

    if "document" in req:
        with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=5000) as setup:
            setup[req["database"]].create_collection(req["collection"])
    log = Recording(capture_inserts="commandStartedEvent" in req.get("observe", []))
    with MongoClient("127.0.0.1", port, directConnection=True, connect=False, serverSelectionTimeoutMS=5000,
                     socketTimeoutMS=5000, event_listeners=listeners(log)) as client:
        if "control" in req:
            with log.changed:
                initial = log.borrowed
            reply = client.admin.command(req["control"])
            with log.changed:
                return {"before": initial, "control": reply.get("ok") == 1,
                        "activity": log.events(extra.TAKE, extra.GIVE), "after": log.borrowed}
        reply = client[req["database"]][req["collection"]].insert_one(dict(req["document"]))
        with log.changed:
            result = {"acknowledged": reply.acknowledged, "cmap": log.events(*req["observe"])}
            if log.capture_inserts:
                result["commands"] = [e for e in log.commands if "commandStartedEvent" in e]
            return result


def observe(port, plan):
    if (type(port) is not int or not 0 < port < 65536
            or type(plan) is not model.Program or plan not in model.histories() + extra.histories()):
        raise ValueError("unreviewed observer input")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    step, = plan.steps
    req = step.request
    try:
        if plan.suite.startswith("unified/"):
            return runner(port, req)
        log = Recording()
        # A direct seed keeps application sockets on the relay. Polling gives
        # each heartbeat a distinct request and an unambiguous timeout.
        options = {"serverMonitoringMode": "poll", "serverSelectionTimeoutMS": 15000,
                   "socketTimeoutMS": 12000, **req["options"]}
        with MongoClient("127.0.0.1", port, directConnection=True, connect=False,
                         serverSelectionTimeoutMS=5000) as setup:
            if "collection" in req:
                collection = setup[model.DATABASE].create_collection(req["collection"])
                if "initial" in req and not collection.insert_many([dict(d) for d in req["initial"]]).acknowledged:
                    raise Violation("unacknowledged initial pool documents")
            with pool_relay.relay(port, plan) as (seed, schedule):
                with MongoClient("127.0.0.1", seed, directConnection=True, connect=True,
                                 event_listeners=listeners(log), **options) as client:
                    run = network if "intercept" in req else interrupted if "filter" in req else population
                    result = run(client, log, schedule, req)
                    schedule.enable(False)
            result["faults"] = schedule.applied
            if "collection" in req:
                result["outcome"] = list(collection.find({}).sort("_id", 1))
            return result
    except PyMongoError as error:
        raise Violation(f"pool observer raised {type(error).__name__} outside the measured call") from error
