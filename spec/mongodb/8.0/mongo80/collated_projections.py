"""Operation and collection comparison rules in terminal projections."""

from .atomic_client import AtomicClient
from .collated_sets import BINARY, ENGLISH, FRENCH
from .model import Model


def compare(left, right):
    return {name: {"$" + name: [left, right]} for name in ("eq", "ne", "gt", "gte", "lt", "lte", "cmp")}


def nested():
    test = {"$eq": ["$upper", "a"]}
    return {
        "filtered": {"$filter": {"input": {"$cond": [test, "$words", None]}, "as": "s",
                                 "cond": {"$or": [{"$eq": ["$$s", "a"]}, {"$eq": ["$$s", "c"]}]}}},
        "mapped": {"$map": {"input": "$words", "as": "s",
                            "in": {"$and": [{"$eq": ["$$s", "a"]}, {"$eq": ["$$s", "A"]}]}}},
        "local": {"$let": {"vars": {"s": {"$cond": [test, "b", "c"]}},
                           "in": {"$cond": [{"$eq": ["$$s", "B"]}, "yes", "no"]}}},
        "sum": {"$reduce": {"input": {"$cond": [test, [1, 2, 3], None]},
                            "initialValue": {"$cond": [test, 1, 0]},
                            "in": {"$cond": [test, {"$add": ["$$value", "$$this"]}, 0]}}},
        "branch": {"$switch": {"branches": [
            {"case": test, "then": "folded"}, {"case": {"$eq": ["$upper", "A"]}, "then": "binary"}],
            "default": "other"}},
        "zipped": {"$zip": {"inputs": [{"$cond": [test, "$evens", "$odds"]},
                                       {"$cond": [test, "$odds", "$evens"]}],
                            "useLongestLength": True, "defaults": [0, {"$cond": [test, 5, 7]}]}},
    }


def cases():
    # The relational projections use only equal linguistic keys. A
    # different spelling is not by itself an ordering specification.
    modes = (None, ENGLISH, BINARY)
    rows = [{"_id": 1, "left": "A", "right": "a"}, {"_id": 2, "left": "word", "right": "WORD"}]
    yield "case", ENGLISH, rows, compare("$left", "$right"), modes

    rows = [{"_id": n, "left": a, "right": b} for n, (a, b) in
            enumerate((("2", "10"), ("100", "2"), ("8", "8"), ("0", "100")))]
    digits = tuple({"locale": "en_US", "numericOrdering": flag} for flag in (False, True))
    yield "digits", None, rows, {**compare("$left", "$right"), "text": {"$strcasecmp": ["$left", "$right"]}}, digits

    rows = [{"_id": 1, "letters": [1, 2, "a", "b", "c", "B"], "text": "12abcB", "lower": "abc"}]
    search = {"found": {"$in": ["A", "$letters"]},
              "first": {"$indexOfArray": ["$letters", "B"]},
              "bounded": {"$indexOfArray": ["$letters", "B", 2, 5]},
              "next": {"$indexOfArray": ["$letters", "B", 4]},
              "byte": {"$indexOfBytes": ["$text", "B"]},
              "point": {"$indexOfCP": ["$text", "B"]},
              "split": {"$split": ["$lower", "B"]}}
    yield "search", None, rows, search, (ENGLISH, BINARY)

    rows = [{"_id": 1, "first": ["a", "B", "c", "c"], "second": ["d", "b", "A"], "third": ["b", "A"]}]
    operations = {"same": {"$setEquals": [["a", "B"], "$third"]},
                  "subset": {"$setIsSubset": ["$third", "$first"]},
                  "union": {"$setUnion": ["$first", "$second"]},
                  "common": {"$setIntersection": ["$first", "$second", "$third"]},
                  "difference": {"$setDifference": ["$first", "$second"]}}
    yield "sets", ENGLISH, rows, operations, modes

    rows = [{"_id": 1, "upper": "A", "words": ["a", "b", "A", "c", "C", "d"],
             "evens": [0, 2, 4], "odds": [1, 3]}]
    yield "scope", ENGLISH, rows, nested(), modes

    rows = [{"_id": i, "label": label} for i, label in enumerate(("cafe", "CAFÉ", "café", "CAFE", "tea"))]
    accent = {"same": {"$eq": ["$label", "cafe"]}, "accent": {"$ne": ["$label", "café"]},
              "hit": {"$in": ["$label", ["CAFE", "tea"]]},
              "position": {"$indexOfArray": [["CAFE", "café", "cafe"], "$label"]}}
    options = (None, {**FRENCH, "caseLevel": True}, {**FRENCH, "strength": 2}, {**FRENCH, "strength": 3}, BINARY)
    yield "accent", FRENCH, rows, accent, options


def programs(driver):
    for label, default, rows, spec, modes in cases():
        name = "collated_projection_" + label
        if driver:
            p = AtomicClient(name)
        else:
            p = Model(name, "words", "catalog_" + name)
        if default:
            command = {"create": p.collection, "collation": default}
            if driver:
                reply = p.catalog.transition(command, "contract", p.collection, p.data, set())
                p.call("write_command_with_opts", {"command": command}, ("client.write_command",),
                       [command], reply=reply)
            else:
                p.issue(command)
        if driver:
            p.insert(rows, many=True)
        else:
            p.issue({"insert": p.collection, "documents": rows})
        for mode in modes:
            pipeline = [{"$sort": {"_id": 1}}, {"$project": spec}]
            opts = {"collation": mode} if mode else {}
            if driver:
                p.aggregate(pipeline, **opts)
            else:
                p.issue({"aggregate": p.collection, "pipeline": pipeline, "cursor": {}, **opts})
        yield p.finish()
