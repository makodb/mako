"""Five explicit encryption examples in the driver prose and C test release."""

from . import qe_explicit as x, queryable as q
from .terms import Bind, Contains, Kind, Long, Ref

DB = "db"
COLL = "explicit_encryption"
TEN = COLL + "_c10"
ENCRYPT = "client.qe_prose_encrypt"
STORE = "client.qe_prose_insert"
FIND = "client.qe_prose_find"
ROUND_TRIP = "client.qe_prose_roundtrip"


def schema(contention):
    indexed, other = q.FIELDS["fields"]
    return {"fields": [{**indexed, "queries": {"queryType": "equality", "contention": Long(contention)}}, other]}


def operation(case, *, predicate=False):
    plain = case in (3, 5)
    yield x.explicit("encrypt_opts_new", ENCRYPT)
    yield x.explicit("encrypt_opts_set_keyid", ENCRYPT, id=q.FIRST)
    yield x.explicit("encrypt_opts_set_algorithm", ENCRYPT, algorithm="Unindexed" if plain else "Indexed")
    if not plain:
        yield x.explicit("encrypt_opts_set_contention_factor", ENCRYPT, contention=Long(10 if case == 2 else 0))
    if predicate:
        yield x.explicit("encrypt_opts_set_query_type", ENCRYPT, queryType="equality")


def history(data, case):
    key, master, _ = q.fixtures(data)
    coll = TEN if case == 2 else COLL
    ns = DB + "." + coll
    config = {"type": 1, "schema": {ns: {**q.state(coll), **schema(10 if case == 2 else 0)}}}
    steps = [q.plain(), *q.seed([key]), q.create(schema(0), coll=COLL, db=DB),
             q.create(schema(10), coll=TEN, db=DB), *q.configure(master), *x.configure(master), *operation(case)]
    indexed = case in (1, 2, 4)
    field = "encryptedIndexed" if indexed else "encryptedUnindexed"
    value = "encrypted indexed value" if indexed else "encrypted unindexed value"
    count = 10 if case == 2 else 1
    for i in range(count):
        slot = "insertPayload" + str(i)
        lookup = q.lookup([q.FIRST])["command"].fields if i == 0 else None
        steps.append(x.explicit("encrypt", ENCRYPT, command=lookup, value=value,
                                expect={"value": Bind(slot, Kind.ENCRYPTED)}))
        payload = Ref(slot, Kind.ENCRYPTED)
        if case >= 4:
            steps.extend([x.explicit("encrypt_opts_destroy", ENCRYPT),
                          x.explicit("decrypt", ROUND_TRIP, value=payload, expect={"value": value}),
                          x.explicit("destroy", ENCRYPT)])
            return q.finish("explicit-prose-" + str(case), steps)
        doc = {field: payload} if indexed else {"_id": 1, field: payload}
        stored = {"_id": Bind("storedId" + str(i), Kind.OBJECT_ID, fresh=True), **doc} if indexed else doc
        cmd = {"insert": coll, "documents": [stored], "ordered": True}
        if indexed:
            cmd["encryptionInformation"] = config
        events = [] if i else [q.event({"listCollections": 1, "filter": {"name": coll}}, DB)]
        steps.append(q.call(STORE, "mongoc_collection_insert_one", database=DB, collection=coll, document=doc,
                            events=[*events, q.event(cmd, DB)], result={"reply": Contains({"insertedCount": 1})}))
    steps.append(x.explicit("encrypt_opts_destroy", ENCRYPT))
    if indexed:
        steps.extend([*operation(case, predicate=True),
                      x.explicit("encrypt", ENCRYPT, value=value, expect={"value": Bind("findPayload", Kind.ENCRYPTED)}),
                      x.explicit("encrypt_opts_destroy", ENCRYPT)])
    query = {field: Ref("findPayload", Kind.ENCRYPTED)} if indexed else {"_id": 1}
    command = {"find": coll, "filter": query}
    if indexed:
        command["encryptionInformation"] = config
    events = [q.event(command, DB), q.vault_metadata(), q.lookup([q.FIRST])]
    rows = [Contains({field: value}) for _ in range(count)]
    steps.extend([q.call(FIND, "mongoc_collection_find_with_opts", database=DB, collection=coll, filter=query,
                         events=events, result={"rows": rows}), x.explicit("destroy", ENCRYPT)])
    return q.finish("explicit-prose-" + str(case), steps)


def histories(inputs):
    return [history(inputs, case) for case in range(1, 6)]
