"""Partition endpoint, cardinality, accumulator and failure witnesses."""

from .aggregate_cases import run
from .buckets import PREFERRED
from .client import Client
from .terms import Long


def samples():
    return [{"_id": i, "v": v} for i, v in enumerate((10, 0, 11, 5, -1, 4, 9, 20))]


def fixed(edges, **options):
    return {"$bucket": {"groupBy": "$v", "boundaries": edges, **options}}


def auto(n, key="$v", **options):
    return {"$bucketAuto": {"groupBy": key, "buckets": n, **options}}


def folded():
    return [{"$sort": {"_id": 1}}, fixed([0, 5, 10, 20], default=20,
            output={"total": {"$sum": "$v"}, "members": {"$push": "$_id"}})]


def histories():
    yield run("fixed_buckets", samples(), [
        [fixed([-2, 0, 5, 10, 20, 21, 50])],
        [fixed([-2, Long(0), 5.0, 10, 21])],
        [fixed([0, 5, 10, 20], default="other")],
        [fixed([0, 5, 10, 20], default=-10, output={"n": {"$count": {}}, "minimum": {"$min": "$v"}})],
        folded(),
        [fixed([-2, 0, 5, 10, 20, 21]), {"$sort": {"_id": 1}}, {"$limit": 3}],
        [{"$match": {"_id": 101}}, fixed([0, 1], default="other")],
    ])
    mixed = [{"_id": 1, "v": 1}, {"_id": 2, "v": "a"}, {"_id": 3, "v": "z"},
             {"_id": 4, "v": None}, {"_id": 5}]
    yield run("bucket_types", mixed, [
        [fixed([0, 1, 2], default="other")], [fixed(["a", "f", "z"], default=0)],
        [fixed(["a", "f", "z"], default="z")], [fixed([0, 1, 2])],
    ])
    yield run("bad_buckets", samples(), [
        [fixed([0])], [fixed([0, 10, 5])], [fixed([0, 5, 5, 10])],
        [fixed([0, "z"])], [fixed([0, 5, 10], default=5)],
        [fixed([-1, 0, 10, 20])], [auto(0)], [auto(-1)],
    ])
    yield run("auto_nonnumeric", [{"_id": 1, "v": "one"}], [[auto(1, granularity="R20")]])
    yield run("auto_buckets", samples(), [
        [auto(1)], [auto(2)], [auto(4, output={"n": {"$sum": 1}, "maximum": {"$max": "$v"}})],
        [auto(10)], [{"$match": {"_id": 100}}, auto(3)],
        [{"$facet": {"chosen": [fixed([-2, 5, 21])], "automatic": [auto(2)]}}],
    ])
    yield run("tied_buckets", [{"_id": i, "v": key} for i, key in enumerate((1, 2, 2, 1))], [
        [auto(2)], [{"$match": {"v": 1}}, auto(5)],
    ])
    yield run("granularity", [{"_id": i} for i in range(100)],
              [[auto(5, "$_id")]] + [[auto(5, "$_id", granularity=g)] for g in PREFERRED])


def clients():
    c = Client("buckets")
    c.insert(samples(), many=True)
    c.aggregate(folded())
    c.aggregate([auto(2, output={"low": {"$min": "$v"}, "n": {"$count": {}}})], wrapped=True)
    c.aggregate([fixed([-2, 0, 5, 10, 20, 21]), {"$sort": {"_id": 1}}], batchSize=2)
    c.find({}, sort={"_id": 1})
    yield c.finish()
