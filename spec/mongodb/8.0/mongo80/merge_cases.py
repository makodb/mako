"""Independent result-key decisions and write-stage read concerns."""

from .atomic_client import AtomicClient
from .client import ClientHistory
from .output import Output, example
from .output_client import execute


def base(name):
    o = example("merge_" + name)
    o.insert(o.destination, [{"_id": 1, "x": -1, "old": 1}, {"_id": 4, "x": 40}])
    return o


def finish(o):
    o.read(o.destination)
    o.read(o.source)
    return o.finish()


def histories():
    for matched in ("merge", "replace", "keepExisting"):
        for missing in ("insert", "discard"):
            o = base(matched + "_" + missing)
            o.run([{"$set": {"copied": "$x"}},
                   {"$merge": {"into": o.destination.collection, "on": "_id",
                               "whenMatched": matched, "whenNotMatched": missing}}])
            yield finish(o)
    o = base("simple")
    o.run([{"$merge": o.destination.collection}])
    yield finish(o)

    o = example("merge_cross", cross=True)
    dst = o.destination
    o.run([{"$merge": {"into": {"db": dst.database, "coll": dst.collection}}}], writeConcern={"w": 1})
    o.inspect()
    yield finish(o)

    for match, key in (("whenMatched", 1), ("whenNotMatched", 2)):
        o = base(match)
        o.run([{"$match": {"_id": key}}, {"$merge": {"into": o.destination.collection, match: "fail"}}])
        yield finish(o)

    for local in (False, True):
        o = base("variables_" + str(int(local)))
        stage = {"into": o.destination.collection, "whenNotMatched": "discard"}
        if local:
            stage["let"] = {"incoming": "$x"}
        ref = "$$incoming" if local else "$$new.x"
        stage["whenMatched"] = [{"$set": {"received": ref, "before": "$x"}}, {"$unset": "old"}]
        o.run([{"$merge": stage}])
        yield finish(o)

    for mode in ("absent", "valid", "immutable"):
        o = example("merge_index_" + mode)
        dst = o.destination
        o.insert(dst, [{"_id": 9, "x": 10, "old": 1}])
        if mode != "absent":
            o.issue(dst, {"createIndexes": dst.collection, "indexes": [
                {"key": {"x": 1}, "name": "by_x", "unique": True}]})
        stages = [{"$match": {"_id": 1}}, {"$set": {"incoming": "$_id"}}]
        if mode != "immutable":
            stages.append({"$unset": "_id"})
        o.run([*stages, {"$merge": {"into": dst.collection, "on": ["x"]}}])
        o.inspect()
        yield finish(o)

    o = example("merge_validation")
    dst = o.destination
    o.issue(dst, {"create": dst.collection, "validator": {"x": {"$lt": 30}}})
    o.insert(dst, [{"_id": 3, "x": 0}])
    for bypass in (False, True):
        o.run([{"$match": {"_id": 3}}, {"$merge": dst.collection}], bypassDocumentValidation=bypass)
        o.read(dst)
    yield finish(o)

    o = Output("merge_mixed")
    dst = o.destination
    o.insert(o.source, [{"_id": i, "x": v} for i, v in enumerate((1, -1, 3, -2, 5), 1)])
    o.issue(dst, {"create": dst.collection, "validator": {"x": {"$gt": 0}}})
    o.insert(dst, [{"_id": 2, "x": 8}, {"_id": 3, "x": 7}])
    o.run([{"$sort": {"_id": 1}}, {"$merge": dst.collection}])
    yield finish(o)

    o = example("merge_position")
    o.run([{"$merge": o.destination.collection}, {"$sort": {"_id": 1}}])
    o.inspect()
    yield finish(o)


def concern_histories():
    for stage in ("$out", "$merge"):
        o = Output("levels_" + stage[1:])
        o.insert(o.source, [{"_id": i, "x": i} for i in (1, 2, 3, 4)])
        for key, level in enumerate(("local", "available", "majority", "linearizable"), 1):
            o.run([{"$match": {"_id": key}}, {stage: o.destination.collection}], readConcern={"level": level})
            o.read(o.destination)
        yield o.finish("replica")


def clients():
    source, dest = AtomicClient("merge_from"), AtomicClient("merge_to")
    source.insert([{"_id": 1, "x": 3}, {"_id": 2, "x": 8}], many=True)
    dest.insert([{"_id": 1, "x": 1, "old": 3}])
    dest.catalog.exists = True
    initial = [*source.calls, *dest.calls]
    call = execute(source, dest, [{"$merge": {"into": dest.collection}}], batchSize=0)
    dest.find({}, sort={"_id": 1})
    source.find({}, sort={"_id": 1})
    yield ClientHistory("driver-merge", (*initial, call, dest.calls[-1], source.calls[-1]))

    source, dest = AtomicClient("inert_from"), AtomicClient("inert_to")
    source.insert([{"_id": 1, "x": 3}, {"_id": 2, "x": 8}], many=True)
    dest.insert([{"_id": 1, "x": 7}])
    dest.catalog.exists = True
    initial = [*source.calls, *dest.calls]
    call = execute(source, dest, [{"$merge": {"into": dest.collection, "whenMatched": "keepExisting",
                                             "whenNotMatched": "discard"}}])
    dest.find({}, sort={"_id": 1})
    source.find({}, sort={"_id": 1})
    yield ClientHistory("driver-merge-inert", (*initial, call, dest.calls[-1], source.calls[-1]))

    for stage in ("$out", "$merge"):
        for level in ("majority", "local", "available", "linearizable"):
            name = stage[1:] + "_" + level
            source, dest = AtomicClient("from_" + name), AtomicClient("to_" + name)
            source.insert([{"_id": i, "x": i * 11} for i in (1, 2, 3)], many=True)
            mode = dest.collection if stage == "$out" else {"into": dest.collection}
            execute(source, dest, [{"$sort": {"x": 1}}, {"$match": {"_id": {"$gt": 1}}}, {stage: mode}],
                    inherited=level)
            dest.find({}, sort={"_id": 1})
            yield ClientHistory("driver-output-" + name, (*source.calls, *dest.calls), "replica")
