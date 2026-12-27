"""Observe only reviewed runCommand and runCursorCommand histories on owned deployments."""

import driver
import pool_target
from mongo80 import generic_commands as model
from mongo80.terms import Violation
from timeout_stream_target import entries


def observe(ports, plan, adapter, node):
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    req = plan.steps[0].request
    port = ports[0]
    balanced = req.get("balanced", False)
    connection = {"loadBalanced": True} if balanced else {"directConnection": len(ports) == 1}
    try:
        with MongoClient("127.0.0.1", port, **connection, serverSelectionTimeoutMS=10000,
                         socketTimeoutMS=10000) as client:
            db = client[model.DATABASE]
            if req.get("seed"):
                if not db[model.COLLECTION].insert_many(req["seed"]).acknowledged:
                    raise Violation("unacknowledged cursor setup")
            else:
                db.create_collection(model.COLLECTION)
            control = pool_target.Control(client, req)
            if "install" in req:
                control.enable(True)
            try:
                if req.get("observer") == "node":
                    import node_observer
                    result = node_observer.execute(node, ports, req)
                else:
                    result, = driver.invoke(adapter, port, plan)
            finally:
                if "install" in control.results:
                    control.enable(False)
            if "off" in control.results:
                result["entries"] = entries(control)
            if "insert" in req["command"]:
                result["stored"] = list(client[req["database"]][model.COLLECTION].find({}, {"_id": 0}))
            return result
    except PyMongoError as error:
        raise Violation("generic command setup or readback failed") from error
