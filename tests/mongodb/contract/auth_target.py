"""Run a frozen authenticated retry against one disposable TLS replica."""

from copy import deepcopy
import secrets

from mongo80 import auth_retries as retry, replica
from mongo80.terms import Violation, same_pattern
import pool_target


class Recording(pool_target.Recording):
    def __init__(self):
        super().__init__()
        self.checkout = []

    def connection(self, name, event):
        if name == retry.CHECKOUT:
            with self.changed:
                self.checkout.append({name: {}})

    def command(self, phase, event):
        # The unified format excludes runner controls and sensitive
        # authentication commands. Their checkouts are still observable.
        if event.command_name in ("configureFailPoint", "saslStart", "saslContinue"):
            return
        fields = {"commandName": event.command_name}
        if phase == "Started" and event.command_name == "ping":
            fields = {"command": {"ping": event.command.get("ping")}, "databaseName": event.database_name}
        with self.changed:
            self.commands.append({"command" + phase + "Event": fields})

    def snapshot(self):
        with self.changed:
            return {"checkout": self.checkout.copy(), "events": self.commands.copy()}


def application(client, req):
    from pymongo import InsertOne
    operation = req["operation"]
    scope, name = operation["object"], operation["name"]
    args = operation.get("arguments", {})
    db = client[req["database"]]
    coll = db[req["collection"]]
    owner = {"client": client, "database": db, "collection": coll}[scope]
    if name == "createChangeStream":
        stream = owner.watch(args["pipeline"])
        return stream.alive, stream
    if name == "clientBulkWrite":
        model, = args["models"]
        insert = model["insertOne"]
        results = client.bulk_write([InsertOne(insert["document"], namespace=insert["namespace"])])
        return results.acknowledged, None
    reads = {
        "listDatabases": lambda: list(client.list_databases(filter=args["filter"])),
        "listDatabaseNames": client.list_database_names,
        "listCollections": lambda: list(db.list_collections(filter=args["filter"])),
        "listCollectionNames": lambda: db.list_collection_names(filter=args["filter"]),
        "aggregate": lambda: list(owner.aggregate(args["pipeline"])),
        "countDocuments": lambda: coll.count_documents(args["filter"]),
        "estimatedDocumentCount": coll.estimated_document_count,
        "distinct": lambda: coll.distinct(args["fieldName"], args["filter"]),
        "find": lambda: list(coll.find(args["filter"])),
        "findOne": lambda: coll.find_one(args["filter"]),
        "listIndexes": lambda: list(coll.list_indexes()),
        "listIndexNames": lambda: list(coll.index_information()),
    }
    if name in reads:
        reads[name]()
        return True, None
    writes = {
        "insertOne": lambda: coll.insert_one(args["document"]),
        "insertMany": lambda: coll.insert_many(args["documents"]),
        "deleteOne": lambda: coll.delete_one(args["filter"]),
        "replaceOne": lambda: coll.replace_one(args["filter"], args["replacement"]),
        "updateOne": lambda: coll.update_one(args["filter"], args["update"]),
        "findOneAndDelete": lambda: coll.find_one_and_delete(args["filter"]),
        "findOneAndReplace": lambda: coll.find_one_and_replace(args["filter"], args["replacement"]),
        "findOneAndUpdate": lambda: coll.find_one_and_update(args["filter"], args["update"]),
        "bulkWrite": lambda: coll.bulk_write([InsertOne(r["insertOne"]["document"]) for r in args["requests"]]),
    }
    result = writes[name]()
    return (result is not None if name.startswith("findOneAnd") else result.acknowledged), None


def failed_ping(db, cmd):
    from pymongo.errors import AutoReconnect, NotPrimaryError, OperationFailure
    try:
        db.command(cmd)
    except (NotPrimaryError, OperationFailure) as exc:
        return (exc.details or {}).get("code")
    except AutoReconnect:
        return "network"
    return None


def settings(port, trust, *, single=False):
    topology = {"directConnection": True} if single else {"replicaSet": replica.SET_NAME}
    return {"host": "127.0.0.1", "port": port, "tls": True, "tlsCAFile": str(trust), **topology,
            "serverSelectionTimeoutMS": 30000, "socketTimeoutMS": 12000, "connectTimeoutMS": 5000}


def account(options):
    from pymongo import MongoClient
    username = "privateRetry"
    password = secrets.token_hex(24)
    with MongoClient(**options) as local:
        local.admin.command({"createUser": username, "pwd": password, "roles": ["root"]})
    options.update(username=username, password=password, authSource="admin", authMechanism="SCRAM-SHA-256")


def exercise(admin, client, log, req):
    from pymongo.errors import PyMongoError

    db = req["database"]
    coll = admin[db][req["collection"]]
    coll.insert_many(req["initial"])
    stream = None
    try:
        enabled = client.admin.command(req["control"])
        ping = failed_ping(client[db], req["ping"])
        try:
            success, stream = application(client, req)
        except PyMongoError:
            # Finish independent checks and cleanup even on terminal error.
            success = False
        events = log.snapshot()
    finally:
        try:
            disabled = admin.admin.command(req["disable"])
        finally:
            # The saved stream stays alive through the last observed event.
            if stream is not None:
                stream.close()
    return {"enabled": enabled.get("ok") == 1, "pingError": ping, "success": success,
            "disabled": disabled.get("ok") == 1, "faults": int(disabled["count"]) - int(enabled["count"]),
            "after": list(coll.find()), **events}


def observe(port, trust, plan):
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    if not any(plan.name == p.name and same_pattern(plan, p) for p in retry.histories()):
        raise ValueError("unregistered authenticated retry")
    options = settings(port, trust)
    req = deepcopy(plan.steps[0].request)
    log = Recording()
    try:
        account(options)
        options.update(req["timing"])
        with MongoClient(**options) as admin, MongoClient(
                **options, appname=req["appName"], event_listeners=pool_target.listeners(log, checkout=True)) as client:
            return exercise(admin, client, log, req)
    except PyMongoError as exc:
        # Account material and command payloads never leave the adapter.
        raise Violation("authenticated retry failed in " + type(exc).__name__) from None
