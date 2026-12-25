"""CreateEncryptedCollection uses a real vault and a separate catalog reader."""

from dataclasses import replace

from . import classic, key_vault as v, qe_catalog, queryable as q
from .terms import Bag, Contains, Kind, TextIncludes, require


MAKE = "client.qe_populate"
REJECT = "client.qe_populate_reject"
VERIFY = "client.qe_populate_state"
VERSION = "client.qe_library"
OWNERS = tuple(q.state().values())
CASES = {"single": (None,), "pair": (None, None), "fixed": (q.FIRST,),
         "mixed": (q.FIRST, None, q.SECOND), "no-output": (None,),
         "missing": (), "bad-id": (True,), "partial": (None, True)}


def version(*, automatic=False):
    api = "mongoc_client_get_crypt_shared_version" if automatic else v.PREFIX + "get_crypt_shared_version"
    return q.call(VERSION, api, result={"loaded": False}, **({"queryable": True} if automatic else
                  {"vault": True, "plain": True}))


def prepared(ids):
    """Require a fresh UUID and majority insertion for each null in traversal order."""
    supplied, final, events, keys = [], [], [], []
    for index, uid in enumerate(ids):
        entry = {"path": "string" + str(index), "bsonType": "string", "keyId": uid}
        supplied.append(entry)
        if uid is None:
            calls, key = v.generated(index)
            events.extend(calls[1].expect.fields["events"])
            keys.append(key)
            uid = key["_id"]
        final.append(dict(entry, keyId=uid))
    return supplied, final, events, keys


def make(case, initial, fields, writes, *, collection=q.COLL):
    missing = case == "missing"
    bad = case in ("bad-id", "partial")
    output = case != "no-output"
    options = {} if missing else {"encryptedFields": {"fields": initial}}
    completed = {"encryptedFields": {"fields": fields}}
    events = list(writes)
    if not missing:
        events.extend(q.event({"create": name, "clusteredIndex": qe_catalog.CLUSTER})
                      for name in q.state(collection).values())
        events.append(q.event({"create": collection, **completed}))
        if not bad:
            events.append(q.event({"createIndexes": collection, "indexes": [q.INDEX]}))
    values = {"input": options}
    if output:
        values["output"] = {} if missing else completed
    rule = REJECT if bad or missing else MAKE
    result = q.call(rule, v.PREFIX + "create_encrypted_collection", plain=True, vault=True,
                    database=q.DB, collection=collection, opts=options, returnOptions=output, provider="local",
                    events=events, result={**values, "name": collection})
    if bad or missing:
        detail = "No 'encryptedFields' are defined" if missing else "create.encryptedFields.fields.keyId"
        error = {"success": False, "error": Kind.POSITIVE if missing else 14, "serverError": bad,
                 "invalidArgument": missing, "message": TextIncludes((detail,))}
        return replace(result, expect=Contains({"events": events, **values, **error}, ("name",)))
    return replace(result, expect=Contains(result.expect.fields, ("error",) if output else ("error", "output")))


def verify(case, fields, keys):
    # Read on the application client independently of the handle that created the collection.
    yield replace(v.readback({"find": v.COLL, "filter": {}}, Bag(keys)), rules=(VERIFY,))
    rows = []
    if case != "missing":
        rows += [Contains({"name": name, "type": "collection",
                           "options": Contains({"clusteredIndex": Contains(qe_catalog.CLUSTER)})}) for name in OWNERS]
    success = case not in ("missing", "bad-id", "partial")
    if success:
        schema = Contains({**q.state(), "fields": [Contains(f) for f in fields]})
        rows.append(Contains({"name": q.COLL, "type": "collection", "options": Contains({"encryptedFields": schema})}))
    yield q.call(VERIFY, "mongoc_database_find_collections_with_opts", database=q.DB, collection=q.COLL,
                 events=[q.event({"listCollections": 1})], result={"rows": Bag(rows)})
    if success:
        indexes = Bag([Contains({"name": "_id_", "key": {"_id": 1}}), Contains(q.INDEX)])
        yield q.call(VERIFY, "mongoc_collection_find_indexes_with_opts", database=q.DB, collection=q.COLL,
                     events=[q.event({"listIndexes": q.COLL, "cursor": {}})], result={"rows": indexes})


def program(case, master):
    require(case in CASES, "unknown encrypted collection declaration")
    initial, final, writes, keys = prepared(CASES[case])
    steps = [q.plain(), *(replace(step, request={**step.request, "clientSlot": 1}) for step in v.seed([])),
             *classic.configure(master, "local"), version(), make(case, initial, final, writes),
             classic.option("destroy"), *verify(case, final, keys)]
    return q.finish("generated-" + case, steps)


def histories(inputs):
    _, master, _ = q.fixtures(inputs)
    return [program(case, master) for case in CASES]
