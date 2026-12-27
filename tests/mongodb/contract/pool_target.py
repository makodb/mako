"""Collect public pool callbacks with a pinned, isolated PyMongo observer."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import socket
import sys
import threading
import time

from mongo80 import pool_events as model, pool_faults, pool_logs, pool_recovery, pool_supplement as extra
from mongo80 import primary_change, replica
from mongo80 import pool_prose
from mongo80.terms import Long, Violation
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
        import gridfs
        import bson
        import dns
        for module, path in ((pymongo, paths[0]), (gridfs, paths[0]), (bson, paths[0]), (dns, paths[1])):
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
        self.started = threading.Event()
        self.during = False
        self.borrowed = 0
        self.capture_inserts = capture_inserts
        self.inserts = []
        self.primary = None

    def wait(self, predicate, description, *, timeout=10):
        with self.changed:
            if not self.changed.wait_for(predicate, timeout=timeout):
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
                if phase == "Started":
                    self.started.set()
            fields = {"commandName": event.command_name}
            if phase == "Started" and event.command_name == "insert":
                self.inserts.append(event.connection_id)
            if self.capture_inserts and phase == "Started" and event.command_name == "insert":
                fields["command"] = {k: event.command[k] for k in ("insert", "documents") if k in event.command}
            self.commands.append({"command" + phase + "Event": fields})
            self.changed.notify_all()

    def events(self, *names):
        return [e for e in self.cmap if next(iter(e)) in names]


def listeners(log, *, checkout=False, checkout_failures=False):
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

        def connection_created(self, event):
            log.connection(extra.CREATED, event)

        pool_closed = pool_created

        def connection_check_out_failed(self, event):
            if checkout_failures:
                log.connection("connectionCheckOutFailedEvent", event)

        def connection_check_out_started(self, event):
            if checkout:
                log.connection("connectionCheckOutStartedEvent", event)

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
                      unknown="Unknown" in log.changes)
        if "install" not in req:
            result["skipped"] = schedule.skipped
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
            raise Violation("application request not observed before installation")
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


def ping(port, req):
    from pymongo import MongoClient
    from pymongo.driver_info import DriverInfo

    log = Recording()
    with MongoClient("127.0.0.1", port, directConnection=True, connect=False,
                     serverSelectionTimeoutMS=5000, event_listeners=listeners(log)) as client:
        database = client[req["database"]]
        database.command(dict(req["command"]))
        log.wait(lambda: log.events(extra.CREATED), "application connection creation")
        log.wait(lambda: log.events(extra.READY), "application connection readiness")
        if "append" in req:
            client.append_metadata(DriverInfo(**req["append"]))
            database.command(dict(req["command"]))
        with log.changed:
            events = log.events(extra.CREATED, extra.READY, extra.TAKE, extra.GIVE, "connectionClosedEvent")
            return {"cmap": events, "commands": list(log.commands)}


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
            reply = client.admin.command(dict(req["control"]))
            with log.changed:
                return {"before": initial, "control": reply.get("ok") == 1,
                        "activity": log.events(extra.TAKE, extra.GIVE), "after": log.borrowed}
        reply = client[req["database"]][req["collection"]].insert_one(dict(req["document"]))
        with log.changed:
            result = {"acknowledged": reply.acknowledged, "cmap": log.events(*req["observe"])}
            if log.capture_inserts:
                result["commands"] = [e for e in log.commands if "commandStartedEvent" in e]
            return result


def retries(client, log, schedule, req):
    from pymongo.errors import OperationFailure

    schedule.enable(True)
    try:
        list(client[req["database"]][req["collection"]].find(req["query"]))
    except OperationFailure as error:
        labels = [label for label in req["fault"]["errorLabels"] if error.has_error_label(label)]
        with log.changed:
            return {"code": error.code, "labels": labels, "commands": list(log.commands),
                    "cmap": log.events(extra.TAKE, extra.GIVE)}
    raise Violation("overload retry attempts escaped the selected find fault")


def election(ports, req):
    from pymongo import MongoClient, ReadPreference, monitoring

    log = Recording()
    owned = {("localhost", port) for port in ports}

    class Topology(monitoring.TopologyListener):
        def opened(self, event):
            pass

        closed = opened

        def description_changed(self, event):
            snapshot = event.new_description
            primary = None
            if snapshot.topology_type_name == primary_change.TYPE:
                for address, server in snapshot.server_descriptions().items():
                    if server.server_type_name == "RSPrimary" and address in owned:
                        primary = address
            with log.changed:
                log.primary = primary
                log.changed.notify_all()

    def insert(client, key):
        collection = client[req["database"]][req["collection"]]
        if not collection.insert_many([dict(d) for d in req[key]]).acknowledged:
            raise Violation("unacknowledged election insert")

    seeds = [f"localhost:{port}" for port in ports]
    opts = {"replicaSet": replica.SET_NAME, "socketTimeoutMS": 45000}
    with MongoClient(seeds, serverSelectionTimeoutMS=10000, w="majority", **opts) as setup:
        insert(setup, "initial")
        with MongoClient(seeds, event_listeners=[*listeners(log), Topology()], **opts, **req["options"]) as client:
            insert(client, "before")
            log.wait(lambda: log.primary is not None, "initial primary")
            with log.changed:
                original = log.primary
            setup.admin.command(dict(req["unfreeze"]), read_preference=ReadPreference.SECONDARY)
            setup.admin.command(dict(req["stepDown"]))
            # A polling operation on the measured client would alter server selection.
            log.wait(lambda: log.primary is not None and log.primary != original, "replacement primary",
                     timeout=req["timeoutMS"] / 1000)
            with log.changed:
                replacement = log.primary
            insert(client, "after")
            with log.changed:
                if any(address not in owned for address in log.inserts):
                    raise Violation("unexpected election write endpoint")
                result = {"before": original[1], "after": replacement[1],
                          "servers": [port for _, port in log.inserts], "commands": list(log.commands),
                          "cmap": log.events(extra.CLEAR)}
        result["outcome"] = list(setup[req["database"]][req["collection"]].find({}).sort("_id", 1))
        return result


class Control:
    """Admin traffic stays on the client designated by the source operation."""

    def __init__(self, setup, request, log=None):
        self.setup = setup
        self.request = request
        self.started = log.started if log else None
        self.results = {}

    def enable(self, active):
        from bson.int64 import Int64
        key = "install" if active else "off"
        if list(self.results) != ([] if active else ["install"]):
            raise Violation("out of order pool installation or cleanup")
        reply = self.setup.admin.command(dict(self.request[key]))
        # Preserve the original BSON integer width in the contract's scalar type.
        if type(reply.get("count")) is Int64:
            reply["count"] = Long(int(reply["count"]))
        self.results[key] = reply


def installed(port, setup, log, options, req):
    from pymongo import MongoClient
    controller = Control(setup, req, log)
    concurrent = "filter" in req
    if not concurrent:
        controller.enable(True)
    try:
        with MongoClient("127.0.0.1", port, directConnection=True, connect=True,
                         event_listeners=listeners(log), **options) as client:
            run = interrupted if concurrent else population
            observed = run(client, log, controller, req)
    finally:
        if "install" in controller.results and "off" not in controller.results:
            controller.enable(False)
    if concurrent:
        collection = setup[model.DATABASE][req["collection"]]
        observed["outcome"] = list(collection.find({}).sort("_id", 1))
    return {**controller.results, "observed": observed}


def recovery_workers(collection, requests, shutdown):
    from pymongo.errors import NotPrimaryError, OperationFailure
    start = threading.Barrier(len(requests), timeout=10)

    def apply(call):
        start.wait()
        try:
            if "filter" in call:
                list(collection.find(call["filter"]))
                return None
            result = collection.insert_one(dict(call["document"]))
            return result.inserted_id if result.acknowledged else None
        except (NotPrimaryError, OperationFailure) as exc:
            if not shutdown:
                raise
            return (exc.details or {}).get("code")

    with ThreadPoolExecutor(max_workers=len(requests)) as pool:
        return list(pool.map(apply, requests))


def recovery_observer(port, setup, log, req):
    from pymongo import MongoClient

    def write(items):
        if type(items) is list:
            return collection.insert_many([dict(d) for d in items]).acknowledged
        return collection.insert_one(dict(items)).acknowledged

    controller = Control(setup, req, log)
    saved = setup[req["database"]].create_collection(req["collection"])
    options = {"serverSelectionTimeoutMS": 15000, **req["options"]}
    if "workers" not in req:
        options["serverMonitoringMode"] = "stream"
    result = {}
    with MongoClient("127.0.0.1", port, directConnection=True, event_listeners=listeners(log), **options) as client:
        collection = client[req["database"]][req["collection"]]
        result["before"] = write(req["before"])
        if "install" in req:
            controller.enable(True)
        try:
            if "workers" in req:
                shutdown = "errorCode" in req["install"]["data"]
                result["workers"] = recovery_workers(collection, req["workers"], shutdown)
            if "intervalMS" in req:
                start = time.monotonic_ns()
                time.sleep(req["intervalMS"] / 1000)
                result["elapsedMS"] = Long((time.monotonic_ns() - start) // 1000000)
            else:
                log.wait(lambda: "Unknown" in log.changes, "Unknown event")
                log.wait(lambda: log.events(extra.CLEAR), "pool clear")
                with log.changed:
                    result.update(unknown="Unknown" in log.changes, waitCount=len(log.events(extra.CLEAR)))
            result["after"] = write(req["after"])
            if req["finalSnapshot"]:
                with log.changed:
                    result["finalCount"] = len(log.events(extra.CLEAR))
                    if req.get("observeUnknownCount"):
                        result["finalUnknown"] = log.changes.count("Unknown")
        finally:
            if "install" in controller.results:
                controller.enable(False)
    return {**controller.results, **result, "outcome": list(saved.find({}).sort("_id", 1))}


def observe(port, plan):
    if type(plan) is not model.Program or plan not in model.histories() + extra.histories() + pool_faults.histories():
        raise ValueError("unreviewed observer input")
    voting = plan.profile == replica.VOTERS
    ports = port if voting else (port,)
    if (type(ports) is not tuple or len(ports) != (3 if voting else 1)
            or any(type(p) is not int or not 0 < p < 65536 for p in ports) or len(set(ports)) != len(ports)):
        raise ValueError("unexpected observer ports")
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    step, = plan.steps
    req = step.request
    try:
        if plan.suite == pool_prose.SUITE:
            import pool_prose_target
            return pool_prose_target.observe(ports, plan)
        if step.rules[0] in pool_logs.RULES:
            import public_logs
            return public_logs.observe(ports, plan, Recording())
        if voting:
            return election(port, req)
        if {extra.OPEN, extra.METADATA}.intersection(step.rules):
            return ping(port, req)
        if plan.suite.startswith("unified/"):
            return runner(port, req)
        log = Recording()
        # Polling gives each heartbeat a distinct request and an unambiguous timeout.
        options = {"serverMonitoringMode": "poll", "serverSelectionTimeoutMS": 15000,
                   "socketTimeoutMS": 12000, **req["options"]}
        with MongoClient("127.0.0.1", port, directConnection=True, connect=False,
                         serverSelectionTimeoutMS=5000) as setup:
            if step.rules[0] in (*pool_recovery.RULES, pool_recovery.LEGACY):
                return recovery_observer(port, setup, log, req)
            if "initial" in req or "filter" in req:
                collection = setup[model.DATABASE].create_collection(req["collection"])
                if "initial" in req and not collection.insert_many([dict(d) for d in req["initial"]]).acknowledged:
                    raise Violation("unacknowledged initial pool documents")
            if "install" in req:
                return installed(port, setup, log, options, req)
            with pool_relay.relay(port, plan) as (seed, schedule):
                with MongoClient("127.0.0.1", seed, directConnection=True, connect=True,
                                 event_listeners=listeners(log), **options) as client:
                    if extra.RETURN in step.rules:
                        run = retries
                    elif "intercept" in req:
                        run = network
                    else:
                        run = interrupted if "filter" in req else population
                    result = run(client, log, schedule, req)
                    schedule.enable(False)
            result["faults"] = schedule.applied
            if "initial" in req or "filter" in req:
                result["outcome"] = list(collection.find({}).sort("_id", 1))
            return result
    except PyMongoError as error:
        raise Violation(f"pool observer raised {type(error).__name__} outside the measured call") from error
