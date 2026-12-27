"""Native binding inlining, constant propagation and error reachability."""
from itertools import product
from expression_let_cases import local, case, run, MODES


def lowering_expressions():
    result = []
    failure = {'$divide': ['$n', 0]}
    for constant, condition in product([1, 0, None, False, [], {}],
        ['$$x', {'$not': ['$$x']}, {'$eq': ['$$x', 1]}, {'$isNumber': '$$x'}]):
        for body in [{'$cond': [condition, 1, ['$$y', '$$y']]},
                     {'$cond': [condition, ['$$y', '$$y'], 1]},
                     {'$ifNull': ['$$x', ['$$y', '$$y']]}]:
            result.append(local({'x': constant, 'y': failure}, body))
    errors = [{'$divide': ['$n', 0]}, {'$subtract': ['$n', 'x']}, {'$mod': ['$n', 0]}]
    for left, right, reverse in product(errors, errors, [False, True]):
        variables = {'a': left, 'b': right} if not reverse else {'b': right, 'a': left}
        for body in [['$$a', '$$b'], ['$$a', '$$b', '$$a', '$$b'],
                     {'$cond': [{'$gt': ['$n', 0]}, '$$a', '$$b']}]:
            result.append(local(variables, body))
    for constant in [1, None, 'x', [], {}]:
        result += [local({'x': constant}, {'$divide': ['$$x', 0]}),
                   local({'x': constant}, {'$add': ['$$x', 1]}),
                   local({'x': constant}, {'$ifNull': ['$$x', 1]})]
    return result


def expression_let_lowering(addresses, client):
    expressions = lowering_expressions()
    cases = [case(expr, mode) for expr, mode in product(expressions, MODES)]
    cases += [case(expr, mode, collection) for expr, mode, collection
              in product(expressions[-15:], MODES[:3], ['empty', 'missing'])]
    return run(addresses, client, 'expression_let_lowering', cases)
