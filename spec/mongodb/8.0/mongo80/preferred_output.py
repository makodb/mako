"""Writing pipelines with inherited collection or database preferences."""

from copy import deepcopy
from dataclasses import dataclass

from . import output, replica
from .client import Call, Client, ClientHistory, event
from .session_client import SessionClient
from .terms import Contains, Long, require


PREFERENCE = {"mode": "secondaryPreferred", "maxStalenessSeconds": 600}
DEFAULTS = {"readConcernLevel": "local", "w": 1}
COLLECTION = "aggregate-write-readPreference"
DATABASE = "db-aggregate-write-readPreference"


@dataclass(frozen=True)
class Preferred(ClientHistory):
    read_level: str = "local"
    write: int = 1


def published(vector):
    require(set(vector) == {"suite", "testIndex", "documents", "pipeline", "preference", "uri"},
            "output example inputs")
    require(vector["preference"] == PREFERENCE and vector["uri"] == DEFAULTS, "pinned preference and concerns")
    suite = vector["suite"]
    require(suite in (COLLECTION, DATABASE), "writing pipeline owner")
    database = suite == DATABASE
    stages = deepcopy(vector["pipeline"])
    terminal = stages[-1]
    old_name = "coll0" if database else "coll1"
    require(terminal in ({"$out": old_name}, {"$merge": {"into": old_name}}), "one output collection")
    name = ("database" if database else "collection") + "_preferred_" + str(vector["testIndex"])
    target = Client(name + "_output")
    source = SessionClient(name)
    if database:
        require(not vector["documents"] and stages[:-1] == [
            {"$listLocalSessions": {}}, {"$limit": 1}, {"$addFields": {"_id": 1}}, {"$project": {"_id": 1}}
        ], "one opaque session replaced with a constant")
        source.start()
        source.insert([{"_id": 1}])
        source.end()
        # The first projection overwrites the only observable field.
        rows, transform = {0: {"_id": 0}}, stages[1:]
    else:
        source.insert(vector["documents"], many=True)
        rows, transform = source.data, stages
    stages[-1] = {"$out": target.collection} if "$out" in terminal else {"$merge": {"into": target.collection}}
    transform[-1] = stages[-1]
    options = {"readConcern": {"level": DEFAULTS["readConcernLevel"]}, "writeConcern": {"w": DEFAULTS["w"]}}
    effect = output.evaluate(("contract", source.collection), ("contract", target.collection),
                             rows, target.catalog, target.data, transform, options, set())
    require(effect.success and not effect.review, "successful write into an empty target")
    target.data = output.publish(target.catalog, effect)
    target.find({}, sort={"_id": 1})
    cmd = {"aggregate": 1 if database else source.collection, "pipeline": stages, "cursor": {}, **options,
           "$readPreference": {**PREFERENCE, "maxStalenessSeconds": Long(PREFERENCE["maxStalenessSeconds"])}}
    req = {"api": "mongoc_database_aggregate" if database else "mongoc_collection_aggregate",
           "collection": "unused" if database else source.collection, "pipeline": stages, "opts": {},
           "ownerPreference": PREFERENCE}
    result = Contains({"success": True, "events": [event(cmd)], "rows": []}, ("error",))
    aggregate = Call(("client.monitor", "client.preferred_output"), "aggregate", req, result)
    profile = replica.STORE if database else "replica"
    return Preferred("driver-" + name, (*source.calls, aggregate, *target.calls), profile)


def histories(vectors):
    for vector in vectors:
        yield published(vector)
