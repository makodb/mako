"""Observe secondary-only seed writes on the checked private three-voter fixture."""

from mongo80 import secondary_seeds as model, voters
from mongo80.terms import Violation


def uri(port, plan, trust):
    if (type(port) is not int or not 0 < port < 65536 or trust is not None or not model.registered(plan)):
        raise ValueError("secondary seed requires a reviewed local program")
    config = plan.steps[0].request["observeSecondarySeed"]
    direct = ""
    if "directConnection" in config:
        direct = "directConnection=" + ("true" if config["directConnection"] else "false") + "&"
    if "replicaSet" in config:
        direct += "replicaSet=" + config["replicaSet"] + "&"
    return (f"mongodb://localhost:{port}/?{direct}retryWrites=false&retryReads=false"
            "&serverSelectionTimeoutMS=8000&socketTimeoutMS=8000")


def identify(result, primary, seed):
    for event in result.get("events", []):
        host = event.pop("host", None)
        for role, port in (("primary", primary), ("secondary", seed)):
            if host in (f"127.0.0.1:{port}", f"localhost:{port}"):
                event["member"] = role
                break
        else:
            raise Violation("write used an unexpected address")
    return result


def ready(primary, secondary, first, seed):
    leader = primary.admin.command({"hello": 1})
    follower = secondary.admin.command({"hello": 1})
    return (leader.get("isWritablePrimary") is True and follower.get("secondary") is True
            and leader.get("setName") == follower.get("setName") == voters.NAME
            and leader.get("me") == follower.get("primary") == f"localhost:{first}"
            and follower.get("me") == f"localhost:{seed}")


def observe(ports, plan, adapter):
    import driver
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError

    first, seed = ports
    uri(seed, plan, None)
    if type(first) is not int or not 0 < first < 65536 or first == seed:
        raise ValueError("two local members required")
    opts = {"directConnection": True, "serverSelectionTimeoutMS": 10000, "socketTimeoutMS": 10000}
    collection = plan.steps[0].request["collection"]
    try:
        with MongoClient("localhost", first, **opts) as leader, MongoClient("localhost", seed, **opts) as follower:
            if not ready(leader, follower, first, seed):
                raise Violation("secondary seed roles not ready")
            rows = leader[model.DATABASE][collection]
            before = list(rows.find({}))
            observed, = driver.invoke(adapter, seed, plan)
            observed = identify(observed, first, seed)
            return dict(observed, before=before, after=list(rows.find({})),
                        topology={"before": True, "after": ready(leader, follower, first, seed)})
    except PyMongoError as error:
        raise Violation("secondary seed fixture check failed") from error
