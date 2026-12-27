"""Five synchronized starts of eight helpers sharing a one-client pool."""

from dataclasses import replace

from . import pool_settings
from .terms import Contains, Elements, Kind, OneOf, same_pattern


SUITE = "session-checkout"
NAME = "driver-session_checkout"
RULE = "client.session_checkout"
COLLECTION = "session_checkout"
WORKERS = ("insertOne", "deleteOne", "updateOne", "bulkWrite", "findOneAndDelete",
           "findOneAndUpdate", "findOneAndReplace", "find")
ROUNDS = 5


def worker(method):
    change = {"$set": {"a": 1}}
    if method == "insertOne":
        body = {"insert": COLLECTION, "documents": [{"_id": Kind.OBJECT_ID}]}
    elif method == "deleteOne":
        body = {"delete": COLLECTION, "deletes": [{"q": {}, "limit": 1}]}
    elif method in ("updateOne", "bulkWrite"):
        body = {"update": COLLECTION, "updates": [Contains({"q": {}, "u": change})]}
    elif method == "find":
        body = {"find": COLLECTION, "filter": {}}
    else:
        body = {"findAndModify": COLLECTION, "query": {}}
        if method == "findOneAndDelete":
            body["remove"] = True
        else:
            body["update"] = change if method == "findOneAndUpdate" else {"a": 1}
    if method != "find":
        body["txnNumber"] = Kind.INT64
    body["lsid"] = {"id": Kind.UUID4}
    absent = ("sessionId",) if method != "find" else ("sessionId", "txnNumber")
    event = {"command": Contains(body, absent), "name": next(iter(body)), "database": "contract",
             "operationId": Kind.INT64}
    return {"success": True, "events": [event]}


def history():
    pool = pool_settings.Pool()
    pool.maximum(1)
    rounds = [[worker(method) for method in WORKERS] for _ in range(ROUNDS)]
    counts = Elements(OneOf(tuple({"distinct": n} for n in range(1, len(WORKERS)))),
                      minimum=ROUNDS, some={"distinct": 1})
    pool.steps.append(pool_settings.local("pop", RULE, {"rounds": rounds, "counts": counts},
                                          collection=COLLECTION, workers=list(WORKERS), sessionTrials=ROUNDS))
    return replace(pool.finish("checkout"), name=NAME, profile="replica", retry_writes=True)


def histories():
    yield history()


def registered(plan):
    return type(plan) is pool_settings.PoolHistory and same_pattern(history(), plan)
