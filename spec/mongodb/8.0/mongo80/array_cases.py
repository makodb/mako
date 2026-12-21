"""Read-only histories for array expressions and scoped iteration."""

from .aggregate_cases import run
from .client import Client


def samples():
    return [{"_id": 1, "a": [4, 1, 2, 1, 3], "b": [8, 9]},
            {"_id": 2, "a": [], "b": [4]},
            {"_id": 3, "a": [-1, 4, 7], "b": []}]


def project(**fields):
    return [{"$sort": {"_id": 1}}, {"$project": fields}]


def traversal():
    return project(
        eligible={"$map": {"input": "$a", "in": {"$gte": ["$$this", 2]}}},
        named={"$map": {"input": "$a", "as": "n", "in": {"n": "$$n", "key": "$_id"}}},
        subset={"$filter": {"input": "$a", "cond": {"$gt": ["$$this", 1]}, "limit": 2}},
        all={"$filter": {"input": "$a", "as": "n", "cond": {"$gt": ["$$n", 1]}, "limit": None}},
        left={"$reduce": {"input": "$a", "initialValue": [10], "in": {"$concatArrays": ["$$value", ["$$this"]]}}},
        right={"$reduce": {"input": {"$reverseArray": "$a"}, "initialValue": [],
                            "in": {"$concatArrays": ["$$value", ["$$this"]]}}})


def positions():
    return project(
        start={"$arrayElemAt": ["$a", 0]}, last={"$arrayElemAt": ["$a", -1]},
        outside={"$arrayElemAt": ["$a", 12]}, low={"$arrayElemAt": ["$a", -12]},
        head={"$slice": ["$a", 2]}, tail={"$slice": ["$a", -2]},
        middle={"$slice": ["$a", 1, 2]}, before={"$slice": ["$a", -20, 1]},
        off={"$slice": ["$a", 20, 1]}, lastTwo={"$slice": ["$a", -2, 3]},
        member={"$in": [1, "$a"]}, first={"$indexOfArray": ["$a", 1]},
        later={"$indexOfArray": ["$a", 1, 2]}, absent={"$indexOfArray": ["$a", 1, 4, 2]},
        bounded={"$indexOfArray": ["$a", 1, 2, 5]})


def transpose():
    return project(
        simple={"$zip": {"inputs": ["$a", "$b"]}},
        padded={"$zip": {"inputs": ["$a", "$b"], "useLongestLength": True}},
        filled={"$zip": {"inputs": ["$a", "$b"], "useLongestLength": True, "defaults": [-1, -2]}},
        numbered={"$zip": {"inputs": ["$a", {"$range": [0, {"$size": "$a"}]}]}},
        ascending={"$range": [2, 9, 3]}, descending={"$range": [8, -1, -3]}, none={"$range": [1, 8, -1]})


def nullable():
    return project(
        array={"$isArray": "$a"}, map={"$map": {"input": "$a", "in": "$$this"}},
        subset={"$filter": {"input": "$a", "cond": True}},
        fold={"$reduce": {"input": "$a", "initialValue": 4, "in": "$$this"}},
        reverse={"$reverseArray": "$a"}, order={"$sortArray": {"input": "$a", "sortBy": 1}},
        combined={"$concatArrays": [[1], "$a"]}, paired={"$zip": {"inputs": [[1], "$a"]}},
        index={"$indexOfArray": ["$a", 1]}, first={"$arrayElemAt": ["$a", 0]},
        safe={"$cond": [{"$isArray": ["$a"]}, {"$size": "$a"}, "missing"]})


def histories():
    yield run("array_ops", samples(), [
        traversal(), positions(), transpose(),
        project(up={"$sortArray": {"input": "$a", "sortBy": 1}},
                down={"$sortArray": {"input": "$a", "sortBy": -1}},
                combined={"$concatArrays": ["$b", "$a", "$b"]},
                all={"$filter": {"input": "$a", "cond": True, "limit": 10}}),
    ])
    yield run("array_null", [{"_id": 1}, {"_id": 2, "a": None}, {"_id": 3, "a": []}], [nullable()])
    yield run("array_nested", [{"_id": 1, "a": [[3, 1], [7], []]}], [
        project(flipped={"$reverseArray": "$a"}, member={"$in": [[3, 1], "$a"]},
                scalar={"$in": [3, "$a"]}, position={"$indexOfArray": ["$a", [7]]},
                flat={"$reduce": {"input": "$a", "initialValue": [], "in": {"$concatArrays": ["$$value", "$$this"]}}},
                nested={"$map": {"input": "$a", "as": "outer", "in": {
                    "$map": {"input": "$$outer", "in": ["$$this", {"$size": "$$outer"}]}}}}),
    ])
    rows = [{"_id": 1, "items": [{"name": "b", "score": 7}, {"name": "a", "score": 3},
                                  {"name": "c", "score": 7}]}]
    yield run("array_sort", rows, [
        project(sorted={"$sortArray": {"input": "$items", "sortBy": {"score": -1, "name": 1}}},
                high={"$map": {"input": {"$filter": {"input": "$items", "as": "s",
                                                     "cond": {"$gte": ["$$s.score", 7]}}}, "in": "$$this.name"}}),
    ])
    bad = [{"$size": "$a"}, {"$size": "$absent"}, {"$map": {"input": "$a", "in": "$$this"}},
           {"$filter": {"input": "$a", "cond": True}}, {"$reduce": {"input": "$a", "initialValue": 0, "in": 1}},
           {"$reverseArray": "$a"}, {"$sortArray": {"input": "$a", "sortBy": 1}},
           {"$zip": {"inputs": [[1], "$a"]}}, {"$indexOfArray": ["$a", 1]}, {"$in": [1, "$a"]}]
    yield run("bad_array_types", [{"_id": 1, "a": "text"}], [project(out=x) for x in bad])
    invalid = [{"$filter": {"input": "$a", "cond": True, "limit": 0}},
               {"$zip": {"inputs": ["$a", "$b"], "defaults": [0, 1]}},
               {"$zip": {"inputs": ["$a", "$b"], "useLongestLength": True, "defaults": [1]}},
               {"$slice": ["$a", 1, -1]}, {"$indexOfArray": ["$a", 1, -1]},
               {"$indexOfArray": ["$a", 1, 0, -2]}, {"$in": [1]}, {"$range": [0, 3, 0]}]
    yield run("bad_array_args", samples(), [project(out=x) for x in invalid])


def clients():
    c = Client("array_expressions")
    c.insert(samples(), many=True)
    c.aggregate(traversal(), batchSize=2)
    c.aggregate(positions(), wrapped=True)
    c.aggregate(transpose())
    c.find({}, sort={"_id": 1})
    yield c.finish()


def sets():
    return [{"_id": 1, "a": [2, 1, 2, 3], "b": [2, 2, 1], "c": [1, 2, 3]},
            {"_id": 2, "a": [2, 2, 1], "b": [1, 2, 1], "c": [2, 1]},
            {"_id": 3, "a": [], "b": [], "c": [4]},
            {"_id": 4, "a": [[1, 2], [1, 2], 1], "b": [[2, 1], [1, 2]], "c": [[1, 2]]},
            {"_id": 5, "a": [False, True, None, 0], "b": [1, None, False], "c": [None]}]


def set_fields():
    return project(
        common={"$setIntersection": ["$a", "$b", "$c"]}, combined={"$setUnion": ["$a", "$b", "$c"]},
        onlyLeft={"$setDifference": ["$a", "$b"]}, onlyRight={"$setDifference": ["$b", "$a"]},
        equal={"$setEquals": ["$a", "$b", "$c"]}, subset={"$setIsSubset": ["$b", "$a"]},
        covered={"$setIsSubset": ["$c", {"$setUnion": ["$a", "$b"]}]},
        one={"$in": [1, {"$setIntersection": ["$a", "$b"]}]})


def boolean_fields():
    return project(
        universal={"$allElementsTrue": ["$a"]}, existential={"$anyElementTrue": ["$a"]},
        none={"$not": [{"$anyElementTrue": ["$a"]}]}, both={"$and": ["$a", "$v"]},
        either={"$or": [False, "$v"]}, vacuous={"$and": []}, opposite={"$or": []})


def set_histories():
    yield run("sets", sets(), [set_fields()])
    rows = [{"_id": i, "a": a, "v": v} for i, (a, v) in enumerate((
        ([], False), ([False, None, 0], None), ([[]], []), ([[False]], ""),
        ([1, 2, -3], -2), ([0, 1], 0), (["", {}], True),
    ))]
    yield run("boolean", rows, [boolean_fields()])


def set_clients():
    c = Client("set_expressions")
    c.insert(sets(), many=True)
    c.aggregate(set_fields(), batchSize=3)
    c.find({}, sort={"_id": 1})
    yield c.finish()
