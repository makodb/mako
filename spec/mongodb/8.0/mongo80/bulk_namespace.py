"""Prose case 11. The last insert fits exactly when its namespace is reused."""

from . import bulk_counts, bulk_payload, bulk_sizes, stable_client
from .client import Call, ClientHistory
from .terms import Contains, Long, Number, RepeatedText, ok, require, same_pattern

PREFIX = "driver-bulk-namespace-"
SPLIT = "client.bulk_namespace"
STORED = "client.bulk_destinations"
INSERT_BYTES = 57  # Insert wrapper, ObjectId and one empty 'a' string.
SECOND = "db." + "c" * 200


def lengths(ns):
    body = {"bulkWrite": 1, "ordered": True, "errorsOnly": True}
    available = (bulk_sizes.LIMIT - bulk_sizes.RESERVE - bulk_sizes.size(body)
                 - bulk_sizes.size({"ns": ns}) - (INSERT_BYTES + 1))
    full, rest = divmod(available, bulk_payload.BSON)
    require(rest >= bulk_sizes.size({"ns": SECOND}), "case 11 has a partial third operation")
    return [bulk_payload.BSON - INSERT_BYTES] * full + [rest - INSERT_BYTES, 1]


def history(split):
    require(type(split) is bool, "namespace variant")
    # Keep the two collections independent without changing their BSON lengths.
    ns = "db.coll" if split else "db.same"
    names = [ns] * len(lengths(ns))
    if split:
        names[-1] = SECOND
    models = [{"insertOne": {"namespace": name, "document": {"a": RepeatedText("b", n)}}}
              for name, n in zip(names, lengths(ns), strict=True)]
    n = len(models)
    request = {"api": "mongoc_bulkwrite_execute", "models": models, "observeOperation": True}
    groups = [(0, n - 1), (n - 1, n)] if split else [(0, n)]
    events, reads = [], []
    for lo, hi in groups:
        ops = [bulk_payload.insert(i, models[i]["insertOne"]["document"]) for i in range(lo, hi)]
        events.append(bulk_counts.event(names[lo], ops, lo == 0))
        database, coll = names[lo].split(".", 1)
        reads.append(bulk_counts.command(STORED, database, {"count": coll, "query": {}},
                                         ok(n=Number(hi - lo, True))))
    result = {"insertedCount": Long(n), "matchedCount": Long(0), "modifiedCount": Long(0),
              "upsertedCount": Long(0), "deletedCount": Long(0)}
    expect = Contains({"events": events, "success": True, "result": result}, ("error", "exception"))
    bulk = Call((SPLIT, "client.monitor", "client.bulk_counts"), "bulkWrite", request, expect)
    suffix = "new" if split else "same"
    return ClientHistory(PREFIX + suffix, (bulk_counts.hello(), bulk, *reads))


def clients():
    yield history(False)
    yield history(True)


def registered(plan):
    return any(same_pattern(plan, p) for p in stable_client.ordinary(clients()))
