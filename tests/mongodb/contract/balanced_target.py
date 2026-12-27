"""Run reviewed load balanced programs through the public pool observer.

The observer only consumes an input schedule. It never imports source
expectations for matching. Command and CMAP sequences end before cleanup.
"""

from contextlib import ExitStack
from copy import deepcopy

import auth_target
import assertion_difference
from mongo80 import lb_programs as model
from mongo80.terms import Contains, Long, Violation, check, same_pattern
import pool_target


def value(x):
    from bson import Int64
    if isinstance(x, Int64):
        return Long(int(x))
    if isinstance(x, dict):
        return {k: value(v) for k, v in x.items()}
    if type(x) is list:
        return [value(v) for v in x]
    return x


def identity(event):
    from bson import ObjectId
    return isinstance(event.service_id, ObjectId)


class Recording(pool_target.Recording):
    def __init__(self, observe):
        super().__init__()
        self.observe = set(observe)
        self.sessions = []
        self.active_ids = set()
        self.invalid = False

    def connection(self, name, event):
        with self.changed:
            fields = {}
            if name == "connectionCheckedOutEvent":
                if event.connection_id in self.active_ids:
                    self.invalid = True
                self.active_ids.add(event.connection_id)
            elif name == "connectionCheckedInEvent":
                if event.connection_id not in self.active_ids:
                    self.invalid = True
                self.active_ids.discard(event.connection_id)
            if name == "poolClearedEvent":
                fields["hasServiceId"] = identity(event)
            elif name in ("connectionClosedEvent", "connectionCheckOutFailedEvent"):
                fields["reason"] = event.reason
            if name in self.observe:
                self.cmap.append({name: fields})

    def command(self, phase, event):
        if event.command_name in (model.CONFIGURE, "saslStart", "saslContinue"):
            return
        key = "command" + phase + "Event"
        with self.changed:
            if phase == "Started":
                self.sessions.append(event.command.get("lsid"))
            if key not in self.observe:
                return
            fields = {"commandName": event.command_name, "hasServiceId": identity(event)}
            if phase == "Started":
                fields["databaseName"] = event.database_name
                fields["command"] = value({k: v for k, v in event.command.items()
                                           if k not in ("lsid", "documents", "$clusterTime")})
            if phase == "Succeeded":
                fields["reply"] = value({"cursor": event.reply["cursor"]} if "cursor" in event.reply else {})
            self.commands.append({key: fields})

    def same_session(self):
        with self.changed:
            return (len(self.sessions) >= 2 and isinstance(self.sessions[-1], dict) and
                    "id" in self.sessions[-1] and self.sessions[-2] == self.sessions[-1])

    def count(self):
        with self.changed:
            if self.invalid:
                raise Violation("inconsistent public checkout identifiers")
            return len(self.active_ids)

    def events(self, channel):
        self.count()
        with self.changed:
            if channel == "command":
                return self.commands.copy()
            if channel == "cmap":
                return self.cmap.copy()
            raise ValueError("unregistered load balancer observation")


def failed(error):
    from pymongo.errors import ConnectionFailure, NotPrimaryError, OperationFailure
    response = isinstance(error, (NotPrimaryError, OperationFailure))
    details = error.details if response else None
    fields = {"success": False, "client": isinstance(error, ConnectionFailure) and not response,
              "transient": error.has_error_label(model.TRANSIENT)}
    if isinstance(details, dict) and "code" in details:
        fields["code"] = details["code"]
    from pymongo.errors import WaitQueueTimeoutError
    if isinstance(error, WaitQueueTimeoutError):
        fields["message"] = str(error).casefold()
    return fields


class Application:
    def __init__(self, stack, ports, settings, req):
        from pymongo import MongoClient, ReadPreference
        self.handles = {}
        self.logs = {}
        self.first = {}
        self.stack = stack
        self.control = None
        for entity in req["entities"]:
            (kind, args), = entity.items()
            name = args["id"]
            if kind == "client":
                many = args["useMultipleMongoses"]
                port = ports["multiple" if many else "single"]
                log = self.logs[name] = Recording(args.get("observeEvents", []))
                listeners = pool_target.listeners(log, checkout_failures=True)
                opts = {**settings, **args.get("uriOptions", {})}
                handle = stack.enter_context(MongoClient("127.0.0.1", port, loadBalanced=True, connect=False,
                                                         event_listeners=listeners, **opts))
            elif kind == "session":
                handle = stack.enter_context(self.handles[args["client"]].start_session())
            elif kind == "database":
                handle = self.handles[args["client"]][args["databaseName"]]
            elif kind == "collection":
                handle = self.handles[args["database"]][args["collectionName"]]
                if args.get("collectionOptions", {}).get("readPreference") == model.PREF:
                    handle = handle.with_options(read_preference=ReadPreference.SECONDARY_PREFERRED)
            else:
                raise ValueError("unregistered load balancer entity")
            self.handles[name] = handle

    def run(self, operation):
        from pymongo.errors import PyMongoError
        try:
            return {"success": True, **self.perform(operation)}
        except PyMongoError as exc:
            return failed(exc)

    def perform(self, operation):
        name = operation["name"]
        target = operation["object"]
        args = deepcopy(operation.get("arguments", {}))
        if target == "testRunner":
            owner = args["client"]
            if name == "assertNumberConnectionsCheckedOut":
                return {"connections": self.logs[owner].count()}
            if name == "assertSameLsidOnLastTwoCommands":
                return {"sameLsid": self.logs[owner].same_session()}
            if name != "failPoint" or self.control is not None:
                raise ValueError("unsupported test runner action")
            client = self.handles[owner]
            response = client.admin.command(args["failPoint"])
            self.control = client, int(response["count"])
            return {"success": response.get("ok") == 1}
        entity = self.handles[target]
        session = self.handles.get(args.get("session"))
        if name == "insertOne":
            result = entity.insert_one(args["document"], session=session)
            return {"success": result.acknowledged}
        if name == "find":
            list(entity.find(args["filter"]))
        elif name == "startTransaction":
            entity.start_transaction()
        elif name == "commitTransaction":
            entity.commit_transaction()
        elif name == "abortTransaction":
            entity.abort_transaction()
        elif name == "createFindCursor":
            identifier = operation["saveResultAsEntity"]
            cursor = entity.find(args["filter"], batch_size=args.get("batchSize", 0), session=session)
            self.stack.callback(cursor.close)
            self.handles[identifier] = cursor
            # Materialize the first batch for the lazy public find API.
            # The first subsequent iteration receives this same document.
            self.first[identifier] = next(cursor, None)
        elif name == "iterateUntilDocumentOrError":
            doc = self.first.pop(target) if target in self.first else next(entity, None)
            return {"document": value(doc)}
        elif name == "close":
            entity.close()
        elif name == "createChangeStream":
            stream = entity.watch(args["pipeline"])
            self.stack.callback(stream.close)
            self.handles[operation["saveResultAsEntity"]] = stream
        elif name == "aggregate":
            list(entity.aggregate(args["pipeline"], batchSize=args["batchSize"]))
        elif name == "createIndex":
            entity.create_index(list(args["keys"].items()), name=args["name"])
        elif name in ("listIndexes", "listCollections"):
            # The list_indexes convenience method has no batch size
            # option. Exercise the driver's public command cursor.
            if name == "listIndexes":
                db, cmd = entity.database, {name: entity.name}
            else:
                db, cmd = entity, {name: 1, "filter": args["filter"]}
            cmd["cursor"] = {"batchSize": args["batchSize"]}
            with db.cursor_command(cmd) as cursor:
                list(cursor)
        else:
            raise ValueError("unregistered load balancer operation")
        return {}

    def exercise(self, req, controls):
        observed = {}
        try:
            observed["results"] = [self.run(op) for op in req["operations"]]
            observed["events"] = [self.logs[c["client"]].events(c["channel"]) for c in req["channels"]]
        finally:
            if self.control is not None:
                client, before = self.control
                # The named client can be on a new service after a
                # disconnect. Also close and count on both owned routers.
                off = client.admin.command(req["disable"])
                counters = [c.admin.command(req["disable"]) for c in controls]
                observed["disabled"] = all(r.get("ok") == 1 for r in [off, *counters])
                observed["faults"] = sum(int(r["count"]) for r in counters) - before
        return observed


class LateClear(assertion_difference.IsolatedDifference):
    """Static classification only. Never expose the authenticated observation."""


class EarlyReturn(assertion_difference.IsolatedDifference):
    """The single discrepancy was the checkout count following getMore."""


def verify(plan, observed):
    expected = plan.steps[0].expect
    try:
        check(expected, observed, {}, "balanced")
    except Violation:
        # Check every other field before assigning a diagnostic. Neither
        # of the following orders can satisfy the original requirement.
        if plan.profile == model.AUTH:
            created, clear, closed, failed = expected["events"][0]
            check({**expected, "events": [[created, closed, failed, clear]]}, observed, {}, "balanced")
            raise LateClear({"eventOrder": [next(iter(e)) for e in observed["events"][0]]}) from None
        if plan.suite == model.ROOT + model.CURSOR and plan.index in (3, 5):
            results = list(expected["results"])
            count = -3  # the assertion immediately before explicit close
            results[count] = Contains({"success": True, "connections": 0})
            check({**expected, "results": results}, observed, {}, "balanced")
            raise EarlyReturn({"beforeClose": observed["results"][count]["connections"]},
                              "getMore error returned the connection before close. Expected one checkout, got zero.")
        raise


def observe(deployment, plan):
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    if not any(plan.name == p.name and same_pattern(plan, p) for p in model.histories()):
        raise ValueError("unknown load balanced program")
    if deployment.profile != plan.profile or deployment.target != "mongodb":
        raise ValueError("private load balanced MongoDB required")
    req = deepcopy(plan.steps[0].request)
    ports = deployment.balanced
    settings = {"serverSelectionTimeoutMS": 30000, "socketTimeoutMS": 12000, "connectTimeoutMS": 5000}
    secure = plan.profile == model.AUTH
    try:
        if secure:
            settings.update(tls=True, tlsCAFile=str(deployment.trust))
            local = {"host": "127.0.0.1", "port": deployment.router_port, **settings}
            auth_target.account(local)
            for key in ("username", "password", "authSource", "authMechanism"):
                settings[key] = local[key]
        with ExitStack() as stack:
            controls = [stack.enter_context(MongoClient("127.0.0.1", port, **settings))
                        for port in deployment.router_ports]
            setup = controls[0]
            if secure:
                setup.admin.command(req["transition"])
            for row in req["initial"]:
                db = setup[row["databaseName"]]
                coll = db.create_collection(row["collectionName"])
                if row["documents"]:
                    coll.insert_many(row["documents"])
            app = Application(stack, ports, settings, req)
            observed = app.exercise(req, controls)
            if secure:
                status = setup.admin.command("connectionStatus")
                observed["authenticated"] = bool(status["authInfo"]["authenticatedUsers"])
            return observed
    except PyMongoError as error:
        raise Violation("load balanced fixture or cleanup failed " + type(error).__name__) from None
