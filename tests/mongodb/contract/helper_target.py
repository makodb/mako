"""Observe public driver helpers against private deployments."""

from contextlib import ExitStack, contextmanager
from io import BytesIO

import bsoncodec
import map_observer
import pool_target
import rust_observer
from mongo80 import driver_helpers, server_routers
from mongo80.terms import Binary, Violation


def native(document):
    from bson import BSON
    return BSON(bsoncodec.encode(document)).decode()


def symbolic(document):
    from bson import BSON
    return bsoncodec.decode(BSON.encode(document))


def observer(routers=()):
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.active = False
            self.events = []

        def started(self, event):
            if self.active:
                entry = {"databaseName": event.database_name, "command": symbolic(event.command)}
                if routers:
                    entry["router"] = routers.index(event.connection_id) + 1 if event.connection_id in routers else 0
                self.events.append(entry)

        def succeeded(self, event):
            pass

        failed = succeeded

    return Commands()


def download(port, req):
    from gridfs import GridFSBucket
    from pymongo import MongoClient
    from pymongo.errors import AutoReconnect, NotPrimaryError, OperationFailure, ServerSelectionTimeoutError

    # Bound the monitor interval in private retry tests. Discovery programs
    # use their own source-specified monitoring options.
    address = {"host": "127.0.0.1", "port": port, "directConnection": True, "heartbeatFrequencyMS": 500,
               "serverSelectionTimeoutMS": 10000, "socketTimeoutMS": 10000}
    listener = observer()
    with ExitStack() as stack:
        def entity(**options):
            client = stack.enter_context(MongoClient(**address, **options, event_listeners=[listener]))
            return client, GridFSBucket(client[req["database"]])

        client, bucket = entity()
        clients = [client.options.retry_reads]
        for name, docs in req["seed"].items():
            if not client[req["database"]][name].insert_many([native(d) for d in docs]).acknowledged:
                raise Violation("unacknowledged GridFS seed")
        if req["options"]:
            client, bucket = entity(**req["options"])
            clients.append(client.options.retry_reads)

        stream = BytesIO()
        control = pool_target.Control(client, req)
        if "install" in req:
            control.enable(True)
        try:
            listener.active = True
            if "filename" in req:
                bucket.download_to_stream_by_name(req["filename"], stream)
            else:
                bucket.download_to_stream(native({"id": req["id"]})["id"], stream)
            result = "success"
        except (NotPrimaryError, OperationFailure) as error:
            result = {"code": (error.details or {}).get("code")}
        except ServerSelectionTimeoutError:
            raise
        except AutoReconnect:
            result = "network"
        finally:
            listener.active = False
            if "install" in control.results:
                control.enable(False)
        return {**control.results, "clients": clients, "events": listener.events,
                "bytes": Binary(stream.getvalue()), "result": result}


def seed(db, documents):
    for name, rows in documents.items():
        if not rows:
            db.create_collection(name)
        elif not db[name].insert_many([native(d) for d in rows]).acknowledged:
            raise Violation("unacknowledged public helper setup")


def file_operation(db, req, listener):
    from gridfs import GridFSBucket
    from gridfs.errors import NoFile
    from pymongo.errors import WriteConcernError
    seed(db, req["seed"])
    bucket = GridFSBucket(db)
    args = native(req["arguments"])
    control = pool_target.Control(db.client, req)
    if "install" in req:
        control.enable(True)
    try:
        listener.active = True
        if req["operation"] == "rename":
            bucket.rename(args["id"], args["newFilename"])
        elif req["operation"] == "renameByName":
            bucket.rename_by_name(args["filename"], args["newFilename"])
        elif req["operation"] == "deleteByName":
            bucket.delete_by_name(args["filename"])
        else:
            raise ValueError("invalid public file operation")
        result = "success"
    except NoFile:
        result = "missing"
    except WriteConcernError as error:
        result = {"writeConcern": error.code}
    finally:
        listener.active = False
        if "install" in control.results:
            control.enable(False)
    documents = {name[3:]: [symbolic(row) for row in db[name].find().sort("_id", 1)]
                 for name in driver_helpers.BUCKET}
    activity = {} if "install" in req else {"events": listener.events}
    return {"result": result, **activity, **control.results, **documents}


def drop_indexes(db, req, listener):
    from pymongo.errors import WriteConcernError
    collection = db[req["collection"]]
    if "documents" in req:
        seed(db, {req["collection"]: req["documents"]})
    index = req["index"]
    observed = {"created": collection.create_index(list(index["keys"].items()), name=index["name"])}
    if "session" in req:
        with db.client.start_session(causal_consistency=req["session"]["causalConsistency"]) as session:
            listener.active = True
            try:
                observed["rows"] = list(collection.find(req["filter"], session=session))
                collection.drop_indexes(session=session)
            finally:
                listener.active = False
            observed.update(result="success", events=listener.events)
    else:
        control = pool_target.Control(db.client, req)
        control.enable(True)
        try:
            collection.drop_indexes()
            observed["result"] = "success"
        except WriteConcernError as error:
            observed["result"] = {"writeConcern": error.code}
        finally:
            control.enable(False)
        observed.update(control.results)
    observed["indexes"] = sorted(index["name"] for index in collection.list_indexes())
    return observed


def application_callback(db, req, listener):
    class ApplicationError(Exception):
        pass

    seed(db, {req["collection"]: []})
    collection = db[req["collection"]]
    failure = ApplicationError()
    attempts = []

    with db.client.start_session(causal_consistency=False) as owner:
        def body(session):
            row = {"sameSession": session is owner, "inTransaction": session.in_transaction}
            attempts.append(row)
            row["inserted"] = collection.insert_one(native(req["document"]), session=session).inserted_id
            if req["reject"]:
                raise failure
            return native(req["value"])

        listener.active = True
        try:
            result = {"value": symbolic(owner.with_transaction(body))}
        except ApplicationError as error:
            result = {"sameException": error is failure}
        finally:
            listener.active = False
        active = owner.in_transaction
    return {"invocations": attempts, "events": listener.events, "result": result, "inTransaction": active,
            "documents": [symbolic(doc) for doc in collection.find({}).sort("_id", 1)]}


def external(port, binary, db, req, *, reduction=False):
    seed(db, {req["collection"]: req["documents"]})
    control = pool_target.Control(db.client, req)
    driver = map_observer if reduction else rust_observer
    control.enable(True)
    try:
        operation = driver.invoke(binary, port, req)
    finally:
        control.enable(False)
    collection = db[req["collection"]]
    documents = [symbolic(row) for row in collection.find({}).sort("_id", 1)]
    if reduction:
        output = db[req["arguments"]["out"]["replace"]]
        return {**control.results, "result": operation, "input": documents,
                "output": [symbolic(row) for row in output.find().sort("_id", 1)]}
    return {**control.results, "operation": operation,
            "indexes": sorted(index["name"] for index in collection.list_indexes()),
            "documents": documents}


def diagnostic(stage, error):
    code = getattr(error, "code", None)
    status = f" ({code})" if type(code) is int else ""
    return Violation(f"helper {stage} raised {type(error).__name__}{status}")


@contextmanager
def helper_phase(stage):
    from pymongo.errors import PyMongoError
    try:
        yield
    except PyMongoError as error:
        raise diagnostic(stage, error) from None


def advance_after_setup(session, initial_time):
    if not initial_time or "clusterTime" not in initial_time:
        raise Violation("missing cluster time after sharded transaction setup")
    session.advance_cluster_time(initial_time)
    clock = session.cluster_time
    if not clock or "clusterTime" not in clock or clock["clusterTime"] < initial_time["clusterTime"]:
        raise Violation("session cluster time precedes the sharded transaction setup")
    return True


def interrupted(ports, req):
    from pymongo import MongoClient
    from pymongo.errors import OperationFailure
    from pymongo.write_concern import WriteConcern
    routers = tuple(("127.0.0.1", p) for p in ports)
    options = {"heartbeatFrequencyMS": 500, "serverSelectionTimeoutMS": 10000, "socketTimeoutMS": 10000}
    listener = observer(routers)
    with ExitStack() as stack:
        controls = [stack.enter_context(MongoClient(host, p, directConnection=True, **options))
                    for host, p in routers]
        setup = controls[0][req["database"]]
        name = req["collection"]
        initial = req["initialData"]
        with helper_phase("transaction setup"), controls[0].start_session() as seeding:
            concern = WriteConcern(**initial["writeConcern"])
            seed_collection = setup[name].with_options(write_concern=concern)
            result = seed_collection.insert_many([native(d) for d in req["documents"]], session=seeding)
            if not result.acknowledged:
                raise Violation("unacknowledged transaction setup")
            initial_time = seeding.cluster_time
        hosts = [f"{host}:{p}" for host, p in routers]
        client = stack.enter_context(MongoClient(hosts, event_listeners=[listener], **options))
        collection = client[req["database"]][name]
        first, second = req["inserts"]
        with client.start_session() as session:
            advanced = initial["advanceClusterTime"] and advance_after_setup(session, initial_time)
            session.start_transaction()
            listener.active = True
            with helper_phase("initial insert"):
                inserted = collection.insert_one(native(first), session=session)
            if len(listener.events) != 1 or not listener.events[0]["router"]:
                raise Violation("first insert must select one private router")
            control = pool_target.Control(controls[listener.events[0]["router"] - 1], req)
            with helper_phase("router control installation"):
                control.enable(True)
            try:
                exception = None
                try:
                    collection.insert_one(native(second), session=session)
                except OperationFailure as error:
                    exception = {"code": error.code, "codeName": (error.details or {}).get("codeName"),
                                 "labels": [label for label in req["labels"] if error.has_error_label(label)]}
                with helper_phase("commit"):
                    session.commit_transaction()
            finally:
                listener.active = False
                with helper_phase("router control removal"):
                    control.enable(False)
        with helper_phase("readback"):
            rows = [symbolic(row) for row in setup[name].find().sort("_id", 1)]
        return {**control.results, "clusterTimeAdvanced": advanced,
                "insertedId": inserted.inserted_id, "exception": exception,
                "events": listener.events, "documents": rows}


def vectors(collection, req, listener):
    import struct
    import warnings
    from bson.binary import Binary as Blob, BinaryVectorDtype

    docs, encoded = [], []
    for i, case in enumerate(req["cases"]):
        if "numbers" in case:
            try:
                value = Blob.from_vector(case["numbers"], BinaryVectorDtype[case["dtype"]], case["padding"])
            except (ValueError, struct.error):
                result = False
            else:
                result = Binary(bytes(value), value.subtype)
                docs.append({"_id": i, "encoded": value})
            encoded.append({"case": i, "value": result})
        if "binary" in case:
            docs.append({"_id": i + 100, "binary": native({"v": case["binary"]})["v"]})
    listener.active = True
    try:
        collection.insert_many(docs)
        saved = list(collection.find({}).sort("_id", 1))
    finally:
        listener.active = False
    decoded, values, raw = [], {}, {}
    for doc in saved:
        if "binary" not in doc:
            continue
        index = doc["_id"] - 100
        raw[index] = doc["binary"]
        with warnings.catch_warnings(record=True) as messages:
            warnings.simplefilter("always")
            try:
                v = raw[index].as_vector()
            except (ValueError, struct.error):
                result = False
            else:
                values[index] = v
                result = {"dtype": v.dtype.name, "padding": v.padding, "data": v.data,
                          "warnings": [w.category.__name__ for w in messages]}
        decoded.append({"case": index, "value": result})
    first = len(req["cases"]) - 1
    second = first - 1
    third = next((d["encoded"] for d in saved if d["_id"] == first and "encoded" in d), None)
    comparisons = {}
    if first in values and second in values and third is not None:
        comparisons = {"bytes12": raw[first] == raw[second], "bytes13": raw[first] == third,
                       "vector12": values[first] == values[second], "vector13": values[first] == third.as_vector()}
    return {"encoded": encoded, "decoded": decoded, "equality": comparisons,
            "events": listener.events, "documents": [symbolic(d) for d in saved]}


def plain_validation(port, req):
    import select
    import socket
    from pymongo import MongoClient
    from pymongo.errors import ConfigurationError
    from mongo80 import plain_validation as model

    rejected = diagnostic_ok = False
    options = model.options(req["field"])
    control = {k: v.replace("\0", "") for k, v in options.items()}
    # A passive loopback listener can detect a connect but cannot complete
    # a handshake or accept any authentication exchange.
    with socket.socket() as sink:
        sink.bind(("127.0.0.1", 0))
        sink.listen(1)
        endpoint = sink.getsockname()
        with MongoClient(*endpoint, connect=False, **control):
            accepted = True
        try:
            with MongoClient(*endpoint, connect=False, **options):
                pass
        except ConfigurationError as exc:
            rejected = True
            diagnostic_ok = model.MESSAGE in str(exc)
        connected = bool(select.select([sink], [], [], 0)[0])
    listener = observer()
    with MongoClient("127.0.0.1", port, directConnection=True, serverSelectionTimeoutMS=4000,
                     event_listeners=[listener]) as client:
        listener.active = True
        ping = client.admin.command(req["command"]).get("ok") == 1
        listener.active = False
    return {"acceptedControl": accepted, "rejected": rejected, "diagnostic": diagnostic_ok,
            "connected": connected, "ping": ping, "events": listener.events}


def observe(port, plan, rust=None, legacy=None, node=None, java=None, *, trust=None, adapter=None):
    import contract
    from mongo80 import vector_helpers
    from mongo80 import handshake_helpers, metadata_updates, plain_validation as plain
    from mongo80.terms import same_pattern
    if type(plan) is not driver_helpers.Program or not any(
            p.name == plan.name and same_pattern(plan, p) for p in contract.helper_programs()):
        raise ValueError("unreviewed public helper program")
    from mongo80 import replica
    routed = plan.profile == server_routers.PROFILE
    pair = routed or plan.profile == replica.VOTERS
    ports = port if pair else (port,)
    if (type(ports) is not tuple or len(ports) != (2 if pair else 1)
            or any(type(p) is not int or not 0 < p < 65536 for p in ports) or len(set(ports)) != len(ports)):
        raise ValueError("invalid private helper ports")
    if plan.suite == contract.pool_queue.SUITE:
        import queue_target
        return queue_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.pool_lifetime.SUITE:
        import lifetime_target
        return lifetime_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.logical_end.SUITE:
        import logical_end_target
        return logical_end_target.observe(ports, plan.steps[0].request, node)
    if plan.suite == contract.monitor_deadlines.SUITE:
        import monitor_budget_target
        return monitor_budget_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.socket_deadlines.SUITE:
        import socket_budget_target
        return socket_budget_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.search_helpers.SUITE:
        import search_helper_target
        return search_helper_target.observe(ports, plan.steps[0].request, node)
    if plan.suite == contract.pool_logging.SUITE:
        import pool_logging_target
        return pool_logging_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.cmap_scripts.SUITE:
        import cmap_target
        return cmap_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.srv_validators.SUITE:
        import srv_validator_target
        return srv_validator_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.retry_origin.SUITE:
        import retry_origin_target
        return retry_origin_target.observe(ports, plan.steps[0].request, java)
    if plan.suite == contract.selection_waiters.SUITE:
        import waiter_target
        return waiter_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.establishment_limits.SUITE:
        import establishment_target
        return establishment_target.observe(ports, plan, trust)
    if plan.suite == contract.scan_cooldown.SUITE:
        import cooldown_target
        return cooldown_target.observe(ports, plan, adapter)
    if plan.suite == contract.overload_options.SUITE:
        import overload_option_target
        return overload_option_target.observe(ports, plan, adapter)
    if plan.suite == contract.prewrite_labels.SUITE:
        import prewrite_target
        return prewrite_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.reply_sections.SUITE:
        import reply_sections_target
        return reply_sections_target.observe(ports, plan, adapter)
    if plan.suite == contract.pool_preparation.SUITE:
        import preparation_target
        return preparation_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.oidc_files.SUITE:
        import oidc_files_target
        return oidc_files_target.observe(port, plan, adapter)
    if plan.suite == contract.oidc_providers.SUITE:
        import oidc_providers_target
        return oidc_providers_target.observe(port, plan.steps[0].request)
    if plan.suite == contract.aws_conversation.SUITE:
        import aws_target
        return aws_target.observe(port, plan, adapter)
    if plan.suite == contract.aws_refresh.SUITE:
        import aws_refresh_target
        return aws_refresh_target.observe(port, plan, adapter)
    if plan.suite == contract.retry_budget.SUITE:
        import retry_budget_target
        return retry_budget_target.observe(ports, plan.steps[0].request)
    if plan.suite == contract.budget_sessions.SUITE:
        import session_budget_target
        return session_budget_target.observe(ports, plan.steps[0].request, node)
    if plan.suite == contract.budget_options.SUITE:
        import budget_target
        return budget_target.observe(ports, plan.steps[0].request, node)
    if plan.suite == contract.read_deadlines.SUITE:
        import read_deadline_target
        return read_deadline_target.observe(port, plan.steps[0].request)
    if plan.suite == contract.catalog_deadlines.SUITE:
        import catalog_deadline_target
        return catalog_deadline_target.observe(ports, plan.steps[0].request, node)
    if plan.suite in contract.catalog_enumeration.SUITES:
        import enumeration_target
        return enumeration_target.observe(ports, plan, adapter)
    if plan.suite == contract.oidc_human.SUITE:
        import oidc_human_target
        return oidc_human_target.observe(port, plan.steps[0].request)
    if plan.suite in (contract.trace_prose.SUITE, contract.trace_fields.SUITE,
                      contract.trace_errors.SUITE, contract.trace_cursors.SUITE):
        import trace_target
        return trace_target.observe(port, plan.steps[0].request, java)
    if plan.suite == contract.socks_prose.SUITE:
        import socks_target
        return socks_target.observe(port, plan.steps[0].request, java, trust)
    if plan.suite == contract.generic_commands.SUITE:
        import generic_target
        return generic_target.observe(ports, plan, adapter, node)
    if plan.suite == contract.dbrefs.SUITE:
        import dbref_target
        return dbref_target.observe(port, plan.steps[0].request)
    if plan.suite == contract.uuid_binary.SUITE:
        import uuid_target
        return uuid_target.observe(port, plan.steps[0].request)
    if plan.suite in (handshake_helpers.SUITE, metadata_updates.SUITE, contract.timeout_prose.SELECTION):
        import handshake_target
        return handshake_target.observe(port, plan)
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    try:
        step, = plan.steps
        req = step.request
        if plan.suite == plain.SUITE:
            return plain_validation(port, req)
        if plan.suite == contract.timeout_vault.SUITE:
            import timeout_vault_target
            return timeout_vault_target.observe(ports, req, node)
        if plan.suite == contract.timeout_tailable.SUITE:
            import timeout_tailable_target
            return timeout_tailable_target.observe(ports, req, node)
        if plan.suite == contract.timeout_streams.SUITE:
            import timeout_stream_target
            return timeout_stream_target.observe(ports, req)
        if plan.suite == contract.timeout_gridfs.SUITE:
            import timeout_gridfs_target
            return timeout_gridfs_target.observe(ports, req)
        if plan.suite == contract.timeout_transactions.SUITE:
            import timeout_transaction_target
            return timeout_transaction_target.observe(ports, req, node)
        if plan.suite == contract.timeout_prose.BATCHES:
            import timeout_target
            return timeout_target.batches(port, req)
        if plan.suite == contract.heartbeat_prose.SUITE:
            import heartbeat_target
            return heartbeat_target.observe(ports, req)
        if plan.suite == contract.monitor_scenarios.SUITE:
            import monitor_scenario_target
            return monitor_scenario_target.observe(port, plan)
        if plan.suite == contract.selection_prose.SUITE:
            import selection_target
            return selection_target.observe(ports, req)
        if plan.suite == contract.server_choice.SUITE:
            import window_target
            return window_target.observe(ports, req)
        if plan.suite == contract.lag_prose.SUITE:
            import lag_target
            return lag_target.observe(ports, step)
        if routed:
            return interrupted(ports, req)
        if step.rules[0] in (driver_helpers.DOWNLOAD, driver_helpers.DISABLED):
            return download(port, req)
        listener = observer()
        use_rust = bool(driver_helpers.RUST.intersection(step.rules))
        options = {} if use_rust else req.get("options", {})
        with MongoClient("127.0.0.1", port, directConnection=True, heartbeatFrequencyMS=500,
                         serverSelectionTimeoutMS=10000, socketTimeoutMS=10000,
                         event_listeners=[listener], **options) as client:
            if use_rust:
                return external(port, rust, client[req["database"]], req)
            if step.rules == (vector_helpers.RULE,):
                return vectors(client[req["database"]][req["collection"]], req, listener)
            if step.rules[0] in (driver_helpers.CUSTOM_ERROR, driver_helpers.CUSTOM_VALUE):
                return application_callback(client[req["database"]], req, listener)
            if driver_helpers.MAP_CONCERN in step.rules:
                return external(port, legacy, client[req["database"]], req, reduction=True)
            call = drop_indexes if step.command == "dropIndexes" else file_operation
            return call(client[req["database"]], req, listener)
    except PyMongoError as error:
        raise diagnostic("outside the measured operation", error) from None
