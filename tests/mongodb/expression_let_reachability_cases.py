"""Constant local bindings affect native control-flow reference counts."""
from itertools import product
from expression_let_cases import local, case, run, MODES


def expression_let_reachability(addresses, client):
    expressions = []
    for value, condition in product([False, True, None, 0, 1, [], {}, '$$REMOVE'],
                                    ['$$x', {'$not': ['$$x']}]):
        repeated = ['$$y', '$$y']
        bodies = [
            {'$switch': {'branches': [{'case': condition, 'then': 1}], 'default': repeated}},
            {'$switch': {'branches': [{'case': condition, 'then': repeated}], 'default': 1}},
            {'$switch': {'branches': [{'case': condition, 'then': 1},
                                      {'case': '$n', 'then': repeated}], 'default': repeated}},
            {'$switch': {'branches': [{'case': '$missing', 'then': 2},
                                      {'case': condition, 'then': 1}], 'default': repeated}},
            {'$and': [condition, '$$y', '$$y']},
            {'$or': [condition, '$$y', '$$y']},
            {'$and': ['$$y', '$$y', condition]},
            {'$or': ['$$y', '$$y', condition]},
            {'$cond': [condition, 1, repeated]},
            {'$ifNull': ['$$x', repeated]},
        ]
        expressions += [local({'x': value, 'y': {'$divide': ['$n', 0]}}, body) for body in bodies]
    return run(addresses, client, 'expression_let_reachability',
               [case(expr, mode) for expr, mode in product(expressions, MODES)])
