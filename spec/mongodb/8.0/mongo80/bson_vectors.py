"""Opaque subtype 9 values, including inputs invalid for a typed vector decoder."""

from dataclasses import replace

from . import stable_client
from .client import simple_commands
from .model import Model
from .terms import Binary


SUITE = "vector-storage"
PROSE = (Binary(bytes.fromhex("100780"), 9), Binary(bytes.fromhex("1007ff"), 9),
         Binary(bytes((16, 7, 128)), 9))


def documents(rows):
    values = {f'{r["dtype_alias"]}-{r["index"]}': Binary(bytes.fromhex(r["canonical_bson"])[17:-1], 9)
              for r in rows if "canonical_bson" in r}
    # The same data bytes under a different subtype must not compare equal.
    values.update(b1=PROSE[0], b2=PROSE[1], b3=PROSE[2], generic=Binary(PROSE[0].data))
    return [{"_id": i, "case": key, "vector": value} for i, (key, value) in enumerate(values.items())]


def history(rows, name="vectors_raw"):
    model = Model(name, "c_" + name)
    docs = documents(rows)
    model.issue({"insert": model.collection, "documents": docs})
    for order in ({"_id": 1}, {"vector": 1, "_id": 1}, {"vector": -1, "_id": 1}):
        model.issue({"find": model.collection, "filter": {}, "sort": order})
    for value in dict.fromkeys(doc["vector"] for doc in docs):
        model.issue({"find": model.collection, "filter": {"vector": {"$eq": value}}, "sort": {"_id": 1}})
    plan = model.finish()
    return replace(plan, steps=tuple(replace(s, rules=(*s.rules, "binary.vector_storage")) for s in plan.steps))


def client(rows):
    plan = history(rows, "vectors_command")
    return next(stable_client.ordinary([simple_commands(plan.name, "client.vector_storage", plan.steps)]))
