"""Public helper calls against private deployments with pinned Python drivers."""

from contextlib import ExitStack
from io import BytesIO

import bsoncodec
import pool_target
from mongo80 import driver_helpers
from mongo80.terms import Binary, Violation


def native(document):
    from bson import BSON
    return BSON(bsoncodec.encode(document)).decode()


def observer():
    from bson import BSON
    from pymongo import monitoring

    class Commands(monitoring.CommandListener):
        def __init__(self):
            self.active = False
            self.events = []

        def started(self, event):
            if self.active:
                command = {k: event.command[k] for k in ("find", "filter") if k in event.command}
                self.events.append({"databaseName": event.database_name,
                                    "command": bsoncodec.decode(BSON.encode(command))})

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


def observe(port, plan):
    if (type(port) is not int or not 0 < port < 65536 or type(plan) is not driver_helpers.Program
            or plan not in driver_helpers.histories()):
        raise ValueError("unreviewed public helper program")
    from pymongo.errors import PyMongoError
    try:
        return download(port, plan.steps[0].request)
    except PyMongoError as error:
        raise Violation(f"helper raised {type(error).__name__} outside the measured operation") from error
