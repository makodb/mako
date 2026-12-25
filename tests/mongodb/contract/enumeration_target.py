"""Exercise registered catalog calls and compare APM addresses with the deployment roles."""

from mongo80 import catalog_enumeration as model, replica
from mongo80.terms import Kind, Violation, same_pattern


def uri(port, plan, trust):
    if (type(port) is not int or not 0 < port < 65536 or trust is not None or
            not any(plan.name == p.name and same_pattern(plan, p) for p in model.registered())):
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


def inventory(result, before):
    names_only = "names" in result
    entries = result.get("names" if names_only else "rows", [])
    try:
        names = entries if names_only else [x["name"] for x in entries]
        if any(type(name) is not str for name in [*names, *before]):
            raise Violation("invalid database name")
        added = sorted(set(names) - set(before))
        out = {**result, "before": before, "added": added, "removed": sorted(set(before) - set(names)),
               "local": "local" in names}
        if not names_only:
            out["addedEmpty"] = [x.get("empty") for x in entries if x["name"] in added]
            if any("shards" in x for x in entries):
                if not all(type(x.get("shards")) is dict and x["shards"]
                           and all(Kind.NONNEGATIVE_NUMBER.accepts(v) for v in x["shards"].values())
                           for x in entries):
                    raise Violation("missing or incomplete shard inventory")
                out["shardDetails"] = True
            else:
                out["shardDetails"] = False
        return out
    except (TypeError, KeyError, AttributeError) as error:
        raise Violation("invalid database enumeration") from error


def seed_collections(db, req):
    for item in req["seed"]:
        coll = db.create_collection(item["name"], **item["options"])
        if coll.create_index(list(item["index"].items())) != "rank_1":
            raise Violation("unexpected enumeration seed index")
        if not coll.insert_one(dict(item["document"])).acknowledged:
            raise Violation("unacknowledged enumeration seed")


def seed_indexes(db, req):
    from pymongo import IndexModel

    if "indexes" not in req:
        return
    coll = db.create_collection(req["collection"])
    indexes = [IndexModel(list(x["key"].items()), **({"unique": True} if x.get("unique") else {}))
               for x in req["indexes"]]
    if coll.create_indexes(indexes) != [x["name"] for x in req["indexes"]]:
        raise Violation("unexpected index names")
    if not coll.insert_one(dict(req["document"])).acknowledged:
        raise Violation("unacknowledged index seed")


def seed_databases(client, endpoint, req, concern):
    from pymongo import MongoClient, ReadPreference

    role = req["observeCatalogMember"]
    read = ReadPreference.SECONDARY if role == "secondary" else ReadPreference.PRIMARY
    with MongoClient("localhost", endpoint, directConnection=role != "mongos",
                     serverSelectionTimeoutMS=10000, socketTimeoutMS=15000) as control:
        reply = control.admin.command({"listDatabases": 1, "nameOnly": True}, read_preference=read)
        before = [x["name"] for x in reply["databases"]]
    for name in (req["database"], req["newDatabase"]):
        db = client.get_database(name, write_concern=concern)
        if not db[req["collection"]].insert_one(dict(req["document"])).acknowledged:
            raise Violation("unacknowledged database seed")
    return before


def observe(ports, plan, adapter):
    import driver
    from pymongo import MongoClient
    from pymongo.errors import PyMongoError
    from pymongo.write_concern import WriteConcern

    step, = plan.steps
    req = step.request
    role = req["observeCatalogMember"]
    primary = ports[0]
    group = plan.profile == replica.VOTERS
    seed = ports[1] if group else primary
    if group and (role not in ("primary", "secondary") or seed == primary):
        raise ValueError("distinct primary and secondary required")
    uri(seed, plan, None)  # Validate setup inputs before creating any fixture.
    endpoint = seed if role == "secondary" else primary
    try:
        with MongoClient("localhost", primary, directConnection=role != "mongos",
                         serverSelectionTimeoutMS=10000, socketTimeoutMS=15000) as client:
            concern = WriteConcern(w=3, wtimeout=8000) if group else WriteConcern(w=1)
            db = client.get_database(req["database"], write_concern=concern)
            if step.command == "listCollections":
                seed_collections(db, req)
            elif step.command == "listIndexes":
                seed_indexes(db, req)
            else:
                before = seed_databases(client, endpoint, req, concern)
            result, = driver.invoke(adapter, seed, plan)
            if step.command == "listDatabases":
                result = inventory(result, before)
            if step.command == "listIndexes":
                result["indexNames"] = [x.get("name") for x in result.get("rows", [])]
            return project(result, endpoint)
    except PyMongoError as error:
        raise Violation("catalog setup failed") from error
