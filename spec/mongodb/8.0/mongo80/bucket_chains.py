"""A shared property of nominal and root-based preferred numbers."""

from math import nextafter

from .bucket_cases import auto, records
from .client import Client
from .granularity import GEOMETRIC, SERIES
from .model import Model
from .renard_cases import AUGUST_2024, DECEMBER_2026
from .terms import Bind, Contains, Distance, Long, Number, Ref, Step, ok, require


PREFIX = "bucket_chain_"


def grids():
    for name, nominal in SERIES.items():
        yield name.replace("-", "_"), name, nominal, GEOMETRIC[name]
    # The additions-only reading has a different origin and period.
    yield "additions", "R80", AUGUST_2024, DECEMBER_2026


def probes(first, second):
    """One integer in the interior of each interval under BOTH readings."""
    require(len(first) == len(second) >= 2 and first[0] == second[0], "common origin and length")
    edges = [*zip(first, second), (first[0] * 10, second[0] * 10)]
    result = []
    for left, right in zip(edges, edges[1:]):
        low, high = 10 * max(left), 10 * min(right)
        require(high - low >= 2, "open intersection with an integer probe")
        result.append((low + high) // 2)
    return result


def trace(keys, origin, name):
    """One independent member per facet. Consecutive facets must share the same cut."""
    require(origin < keys[0] and keys[-1] < 10 * origin, "one decade")
    pipeline, expected = {}, {}
    for i, key in enumerate(keys):
        label = "point" + str(i)
        output = {"members": {"$push": "$_id"}, "count": {"$sum": 1}}
        pipeline[label] = [{"$match": {"_id": i}}, auto(1, granularity=name, output=output)]
        low = Ref("edge" + str(i)) if i else Number(origin)
        high = Number(10 * origin)
        if i + 1 < len(keys):
            # The probes are small exact integers. The next representable
            # binary64 numbers on either side implement strict inequalities
            # for every allowed integer and floating-point boundary.
            following = keys[i + 1]
            require(key < following, "increasing interior probes")
            interior = Distance(nextafter(key, following), nextafter(following, key))
            high = Bind("edge" + str(i + 1), interior)
        expected[label] = [{"_id": {"min": low, "max": high}, "count": 1, "members": [i]}]
    return pipeline, [expected]


def trial(label, name, first, second, *, driver):
    keys = probes(first, second)
    docs = records(*keys)
    branches, rows = trace(keys, 10 * first[0], name)
    pipeline = [{"$facet": branches}]
    title = PREFIX + label
    if driver:
        c = Client(title)
        c.insert(docs, many=True)
        request = {"aggregate": c.collection, "pipeline": pipeline, "cursor": {}}
        c.call("aggregate", {"pipeline": pipeline, "opts": {}},
               ("client.aggregate", "client.agg_disk", "client.bucket_chain"), [request],
               absent=("batchSize", "allowDiskUse"), rows=rows)
        c.find({}, sort={"_id": 1}, batchSize=len(docs) + 1)
        return c.finish()
    model = Model("aggregate-" + title, "agg_" + title)
    coll = model.collection
    model.issue({"insert": coll, "documents": docs}, sequence="documents")
    request = {"aggregate": coll, "pipeline": pipeline, "cursor": {}, "$db": model.database}
    cursor = Contains({"id": Long(0), "ns": model.database + "." + coll, "firstBatch": rows})
    model.steps.append(Step(("wire.frame", "wire.body", "aggregate.read", "stage.facet", "bucket.chain"),
                            request, ok(cursor=cursor)))
    model.issue({"find": coll, "sort": {"_id": 1}, "batchSize": len(docs) + 1})
    return model.finish()


def histories():
    for grid in grids():
        yield trial(*grid, driver=False)


def clients():
    for grid in grids():
        yield trial(*grid, driver=True)
