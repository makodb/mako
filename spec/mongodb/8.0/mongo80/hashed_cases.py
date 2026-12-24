"""Pinned BSON index key vectors and numeric equivalence."""

from . import hash_values
from .array_cases import project
from .client import Client
from .collation_cases import french
from .conversion_cases import docs
from .model import Model
from .placement import cursor
from .terms import Bind, Kind, Long, Ref, Step

OP = "$toHashedIndexKey"
TEXT = "string to hash"
FRACTIONS = (2.3, 2.2, 2.9)


def vectors():
    for name, examples in (("numbers", hash_values.NUMBERS), ("other", hash_values.OTHER)):
        yield name, docs(*(v for group, _ in examples for v in group))


def histories():
    for name, values in vectors():
        m = Model("index_vectors_" + name, "index_vectors_" + name)
        m.issue({"insert": m.collection, "documents": values})
        m.issue({"aggregate": m.collection, "pipeline": project(key={OP: "$v"}), "cursor": {}})
        yield m.finish()

    m = Model("index_key_inline", "index_key_inline")
    m.issue({"aggregate": 1, "pipeline": [{"$documents": [{"val": TEXT}]},
             {"$addFields": {"hashedVal": {OP: "$val"}}}], "cursor": {}})
    yield m.finish()

    m = Model("index_key_text", "index_key_text")
    m.issue({"insert": m.collection, "documents": docs(TEXT)})
    for options in ({}, {"collation": french()}):
        stages = project(value={OP: "$v"}, literal={OP: TEXT})
        m.issue({"aggregate": m.collection, "pipeline": stages, "cursor": {}, **options})
    yield m.finish()

    m = Model("index_key_numeric", "index_key_numeric")
    values = docs(*FRACTIONS, Long(2))
    m.issue({"insert": m.collection, "documents": values})
    rows = [{"_id": doc["_id"], "key": Bind("index_key", Kind.INT64) if i == 0 else Ref("index_key", Kind.INT64)}
            for i, doc in enumerate(values)]
    command = {"aggregate": m.collection, "pipeline": project(key={OP: "$v"}), "cursor": {}, "$db": m.database}
    m.steps.append(Step(("wire.frame", "wire.body", "index_key.truncate"), command,
                        cursor(rows, m.database + "." + m.collection)))
    yield m.finish()


def clients():
    for name, values in vectors():
        c = Client("index_vectors_" + name)
        c.insert(values, many=True)
        c.aggregate(project(key={OP: "$v"}), batchSize=8)
        yield c.finish()

    c = Client("hashed_index")
    c.insert(docs(TEXT, TEXT, TEXT), many=True)
    c.aggregate(project(value={OP: "$v"}), batchSize=2, collation=french())
    yield c.finish()
