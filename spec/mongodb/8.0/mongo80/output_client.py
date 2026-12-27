"""libmongoc collection aggregate with an output stage and independent readback."""

from .atomic_client import AtomicClient
from .client import ClientHistory
from .output import evaluate, publish
from .query import nat
from .terms import Contains, Kind, require


def execute(source, destination, stages, *, wrapped=False, inherited=None, **opts):
    require(source.collection != destination.collection and source.data, "two collections")
    batch = nat(opts.get("batchSize", 0))
    options = {k: v for k, v in opts.items() if k != "batchSize"}
    if inherited is not None:
        require("readConcern" not in opts, "collection concern only")
        options["readConcern"] = {"level": inherited}
    effect = evaluate(("contract", source.collection), ("contract", destination.collection), source.data,
                      destination.catalog, destination.data, stages, options, set())
    command = {"aggregate": source.collection, "pipeline": stages,
               "cursor": {"batchSize": batch} if batch else {}, **options}
    args = {"pipeline": {"pipeline": stages} if wrapped else stages, "opts": opts}
    rules = ["client.output"]
    if inherited is not None:
        args["collectionReadConcern"] = inherited
        rules.append("client.output_read")
    if "$merge" in stages[-1]:
        rules.append("client.output_merge")
    if "batchSize" in opts:
        rules.append("client.output_batch")
    if "let" in opts:
        rules.append("client.agg_let")
    error = {}
    if not effect.success:
        rules.append("client.output_error")
        error["error"] = Contains({"message": Kind.NONEMPTY})
        if effect.review == "merge.inert_accept":
            rules.append("client.merge_inert")
            error["error"] = Contains({"message": Kind.NONEMPTY, "code": 51181})
    source.call("aggregate", args, tuple(rules), [command], absent=("batchSize",),
                success=effect.success, rows=[], **error)
    destination.data = publish(destination.catalog, effect)
    return source.calls[-1]


def histories():
    for name, conflict in (("complete", False), ("unique", True)):
        source = AtomicClient("out_from_" + name)
        target = AtomicClient("out_to_" + name)
        source.insert([{"_id": i, "x": 1 if conflict else i} for i in (1, 2, 3)], many=True)
        target.insert([{"_id": 7, "x": 7}])
        target.setup({"createIndexes": target.collection, "indexes": [
            {"key": {"x": 1}, "name": "unique_x", "unique": True}]})
        prefix = [*source.calls, *target.calls]
        call = execute(source, target, [{"$match": {"$expr": {"$gte": ["$_id", "$$low"]}}},
                                       {"$out": target.collection}], wrapped=conflict, let={"low": 2},
                       batchSize=3 if conflict else 0, writeConcern={"w": 1})
        target.find({}, sort={"_id": 1})
        source.find({}, sort={"_id": 1})
        yield ClientHistory("driver-output-" + name, (*prefix, call, target.calls[-1], source.calls[-1]))
