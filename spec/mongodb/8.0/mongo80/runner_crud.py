"""Runner CRUD inputs, including identical competing entries in an unordered batch."""

from copy import deepcopy
from itertools import permutations

from . import collection_bulk, crud_programs, writes
from .client import Client
from .terms import Contains, Kind, OneOf, require


SUITE = "poc-crud"
DUPLICATES = "client.runner_duplicates"


def unordered(docs, initial):
    require(len(docs) == 3 and docs[0] == docs[1] != docs[2], "two identical entries and another insert")
    # A single failing original position can vary independently of the
    # successful count, the server code and the committed documents.
    outcomes, documents = set(), None
    for order in permutations(range(len(docs))):
        state = deepcopy(initial)
        failures = []
        for position in order:
            command = {"insert": "batch", "documents": [docs[position]]}
            result = writes.insert(state, command, set()).fields
            if "writeErrors" in result:
                failures.append(position)
        require(len(failures) == 1 and (documents is None or state == documents),
                "one rejected statement and a deterministic final collection")
        outcomes.add(failures[0])
        documents = state
    require(outcomes == {0, 1}, "either copy can lose, the third row must be inserted")
    errors = OneOf(tuple(writes.write_error(i, 11000) for i in sorted(outcomes)))
    return documents, Contains({"insertedCount": len(documents) - len(initial), "writeErrors": [errors]},
                               ("insertedId",))


def compile_program(row):
    require(set(row) == {"testIndex", "method", "arguments", "initial", "level"},
            "runner CRUD inputs only")
    index = row["testIndex"]
    require(type(index) is int and index in (0, 1, 3) and row["method"] == {
        0: "bulkWrite", 1: "insertMany", 3: "aggregate"}[index], "reviewed CRUD case")
    args = row["arguments"]
    initial = row["initial"]
    if index == 3:
        require(len(initial) == 2 and row["level"] == "majority"
                and args["pipeline"][-1] == {"$out": initial[1]["collectionName"]},
                "inherited majority read and existing sink")
        return crud_programs.published({"suite": SUITE, "testIndex": index, "profile": "replica",
                                        "initial": initial, "default": None, "level": row["level"],
                                        "steps": [{"name": row["method"], "arguments": args}]})
    require(len(initial) == 1 and row["level"] is None, "one ordinary collection")
    docs = initial[0]["documents"]
    if index == 0:
        return collection_bulk.published({"suite": SUITE, "testIndex": index, "documents": docs, "arguments": args})
    require(set(args) == {"ordered", "documents"} and args["ordered"] is False, "unordered documents")
    c = Client("runner_unordered")
    c.insert(docs, many=True)
    c.data, reply = unordered(args["documents"], c.data)
    cmd = {"insert": c.collection, **args}
    c.call("insert_many", {"documents": args["documents"], "opts": {"ordered": False}},
           (DUPLICATES, "client.write_error"), [cmd], success=False, reply=reply,
           error=Contains({"domain": "server", "code": 11000, "message": Kind.NONEMPTY}))
    c.find({}, sort={"_id": 1})
    return c.finish()
