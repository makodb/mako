"""Exercise registered catalog calls and compare APM addresses with the deployment roles."""

from mongo80 import enumerate_collections as model, replica
from mongo80.terms import Violation, same_pattern


def uri(port, plan, trust):
    if (type(port) is not int or not 0 < port < 65536 or trust is not None or
            not any(plan.name == p.name and same_pattern(plan, p) for p in model.histories())):
        raise ValueError("catalog observer requires a reviewed program")
    role = plan.steps[0].request["observeCatalogMember"]
    # Seed with a secondary and request secondary reads to distinguish the enumeration rule.
    query = {"primary": f"replicaSet={replica.SET_NAME}&readPreference=secondary",
             "secondary": "directConnection=true&readPreference=secondary",
             "mongos": "directConnection=false", "standalone": "directConnection=true"}[role]
    return f"mongodb://localhost:{port}/?{query}&retryReads=false&serverSelectionTimeoutMS=8000&socketTimeoutMS=8000"


def project(result, expected_port):
    events = result.pop("events")
    if not events:
        raise Violation("missing catalog command event")
    route, identities = [], set()
    for item in events:
        endpoint = item.pop("host")
        server = item.pop("server")
        route.append(endpoint in (f"localhost:{expected_port}", f"127.0.0.1:{expected_port}"))
        identities.add((endpoint, server))
    return {**result, "route": all(route), "sameServer": len(identities) == 1,
            "first": events[0], "more": events[1:]}


def observe(ports, plan, adapter):
    import driver
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    from pymongo.write_concern import WriteConcern

    req = plan.steps[0].request
    role = req["observeCatalogMember"]
    primary = ports[0]
    group = plan.profile == replica.VOTERS
    seed = ports[1] if group else primary
    if group and (role not in ("primary", "secondary") or seed == primary):
        raise ValueError("distinct primary and secondary required")
    try:
        with MongoClient("localhost", primary, directConnection=role != "mongos",
                         serverSelectionTimeoutMS=10000, socketTimeoutMS=15000) as client:
            concern = WriteConcern(w=3, wtimeout=8000) if group else WriteConcern(w=1)
            db = client.get_database(req["database"], write_concern=concern)
            for item in req["seed"]:
                coll = db.create_collection(item["name"], **item["options"])
                if coll.create_index(list(item["index"].items())) != "rank_1":
                    raise Violation("unexpected enumeration seed index")
                if not coll.insert_one(dict(item["document"])).acknowledged:
                    raise Violation("unacknowledged enumeration seed")
            result, = driver.invoke(adapter, seed, plan)
            return project(result, seed if role == "secondary" else primary)
    except PyMongoError as error:
        raise Violation("catalog setup failed") from error
