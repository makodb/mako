"""Four count and distinct routes with the same predicate and ordinary options."""

from . import estimated
from .client import Client
from .crud_pairs import Pair
from .histories import seed
from .terms import Bag, Long, Number, ok, require

SHARED = {"collation": {"locale": "simple"}, "hint": "_id_", "maxTimeMS": 0, "comment": {"kind": 42}}
COUNT = {**SHARED, "skip": 1, "limit": 2}
ESTIMATE = {k: SHARED[k] for k in ("comment", "maxTimeMS")}


def compile_call(name, binding, args):
    method = binding["operation"]
    c = Client(name)
    c.insert(seed(), many=True)
    opts = dict(args)
    if method == "estimatedDocumentCount":
        c.calls.append(estimated.estimate(c.collection, opts, len(c.data)))
        return c.finish(), len(c.calls)-1

    selector = opts.pop("filter")
    require(selector == {"group": 1}, "one integer group")
    rows = [r for r in c.data.values() if r["group"] == selector["group"]]
    field = opts.pop("fieldName", None)
    if method == "countDocuments":
        # The native helper moves skip and limit into the pipeline and copies other options.
        stages = [{"$match": selector}]
        n = len(rows)
        if "skip" in opts:
            stages.append({"$skip": opts["skip"]})
            n = max(0, n - opts["skip"])
        if "limit" in opts:
            stages.append({"$limit": opts["limit"]})
            n = min(n, opts["limit"])
        stages.append({"$group": {"_id": 1, "n": {"$sum": 1}}})
        command = {"aggregate": c.collection, "pipeline": stages, "cursor": {},
                   **{k: v for k, v in opts.items() if k in SHARED}}
        c.call("count_documents", {"filter": selector, "opts": opts}, (), [command],
               absent=tuple(sorted(COUNT.keys() - command.keys())), count=Long(n))
    else:
        require(method in ("count", "distinct"), "command fallback")
        base = {method: c.collection, "query": selector}
        if method == "distinct":
            require(field == "_id", "unique integer key")
            base["key"] = field
            reply = ok(values=Bag([r[field] for r in rows]))
        else:
            skip = opts.get("skip", 0)
            limit = opts.get("limit", len(rows))
            reply = ok(n=Number(len(rows[skip:skip + limit]), True))
        command = {**base, **opts}
        c.call("read_command_with_opts", {"command": base, "opts": opts}, (), [command],
               absent=tuple(sorted(COUNT.keys() - command.keys())), reply=reply)
    return c.finish(), len(c.calls)-1


def pairs():
    for method, samples in (("count", COUNT), ("countDocuments", COUNT), ("estimatedDocumentCount", ESTIMATE),
                            ("distinct", SHARED)):
        args = {} if method == "estimatedDocumentCount" else {"filter": {"group": 1}}
        if method == "distinct":
            args.update(fieldName="_id")
        for key, value in samples.items():
            yield Pair("Collection." + method, key, value, args, compile_call,
                       "client.crud_" + {"count": "legacy_count", "estimatedDocumentCount": "estimate",
                                        "countDocuments": "count", "distinct": "distinct"}[method])
