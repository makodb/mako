"""Native N initializer conversion through lexical and conditional bindings."""
from itertools import product
from expression_let_cases import case, local, run, MODES


def initializer_expressions():
    bodies = ['$$x', {'$isNumber': '$$x'}, {'$isArray': '$$x'}, {'$eq': ['$$x', 1]}, {'$not': ['$$x']},
              {'$cond': ['$v', [], 1]}, {'$cond': ['$v', '$$x', 1]},
              {'$ifNull': ['$$x', 1]}, {'$ifNull': [None, '$$x', 1]},
              {'$ifNull': ['$missing', '$$x']}, {'$ifNull': ['$v', '$$x']},
              {'$switch': {'branches': [{'case': '$v', 'then': '$$x'}], 'default': 1}},
              local({'z': '$$x'}, {'$ifNull': ['$$z', 1]})]
    expressions = []
    for operand, body in product([1, None, 'x', '$v', '$$REMOVE', '$missing'], bodies):
        expr = local({'x': operand}, body)
        expressions += [expr, {'$ifNull': [expr, 1]}, {'$cond': ['$v', expr, 1]}]
    return expressions


def expression_let_initializers(addresses, client):
    return run(addresses, client, 'expression_let_initializers',
               [case(expr, mode) for expr, mode in product(initializer_expressions(), MODES)])


def expression_let_initializer_reuse(addresses, client):
    bodies = [
        {'$cond': ['$$x', '$$x', None]}, {'$cond': ['$$x', [], '$$x']},
        {'$cond': ['$$x', [], None]}, {'$cond': [{'$not': ['$$x']}, '$$x', []]},
        {'$switch': {'branches': [{'case': '$$x', 'then': '$$x'}], 'default': None}},
        {'$and': ['$$x', '$$x']}, {'$or': ['$$x', '$$x']},
        {'$isNumber': {'$ifNull': ['$$x', '$$x']}},
        {'$cond': ['$$x', None, []]}, {'$cond': ['$$x', None, '$$x']},
        {'$switch': {'branches': [{'case': '$$x', 'then': []}], 'default': None}},
        {'$switch': {'branches': [{'case': '$$x', 'then': None}], 'default': []}},
    ]
    cases = [case(local({'x': operand}, body), mode)
             for operand, body, mode in product(['$v', '$missing', None, False, 1, '$$REMOVE'], bodies, MODES)]
    return run(addresses, client, 'expression_let_initializer_reuse', cases)
