"""Local references traverse every implemented expression evaluator family."""
from itertools import product
from expression_let_cases import BSON_VALUES, MODES, case, local, run


def expression_let_operators(addresses, client):
    bodies = ['$$x', {'$abs': '$$x'}, {'$ceil': '$$x'}, {'$floor': '$$x'}, {'$trunc': ['$$x', 0]},
        {'$add': ['$$x', 1]}, {'$multiply': ['$$x', 2]}, {'$divide': ['$$x', 2]}, {'$mod': ['$$x', 2]},
        {'$bitAnd': ['$$x', 3]}, {'$bsonSize': '$$x'}, {'$binarySize': '$$x'}, {'$tsSecond': '$$x'},
        {'$reverseArray': '$$x'}, {'$concatArrays': ['$$x', []]}, {'$range': [0, 3, '$$x']},
        {'$setUnion': ['$$x', []]}, {'$allElementsTrue': ['$$x']}, {'$in': ['$$x', [1, None]]},
        {'$indexOfArray': [[1, None], '$$x']}, {'$arrayToObject': '$$x'}, {'$objectToArray': '$$x'},
        {'$getField': {'field': 'a', 'input': '$$x'}}, {'$setField': {'field': 'a', 'input': '$$x', 'value': 1}},
        {'$first': '$$x'}, {'$minN': {'n': 1, 'input': '$$x'}},
        {'$median': {'input': '$$x', 'method': 'approximate'}}, {'$sum': '$$x'}, {'$avg': '$$x'},
        {'$min': '$$x'}, {'$mergeObjects': ['$$x', {}]}, {'$eq': ['$$x', 1]},
        {'$isArray': '$$x'}, {'$type': '$$x'}, {'$ifNull': ['$$x', 1]}]
    # The direct set result has unspecified element order. Ordinary arrays and
    # arrays nested inside a set retain their order in the comparison.
    cases = [case(local({'x': '$v'}, body), mode, source_value=index,
                  set_result=isinstance(body, dict) and '$setUnion' in body)
             for index, body, mode in product(range(len(BSON_VALUES)), bodies, MODES)]
    return run(addresses, client, 'expression_let_operators', cases)
