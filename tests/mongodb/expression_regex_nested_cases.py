"""Regex results used by other expressions, including native binding pruning."""
from itertools import product
from expression_regex_cases import ABSENT, OPERATORS, case, expression, run, value_index
from expression_sequence_cases import MODES


def expression_regex_nested(addresses, client):
    null = {'$add': [None, '$zero']}
    divide = {'$divide': [1, '$zero']}
    arguments = [[None, 'a', ABSENT], ['$v', 'a', ABSENT], [None, '$v', ABSENT],
                 [None, '$v', '$v'], [null, '$v', ABSENT], [null, 'a', '$v'],
                 ['a', null, '$v'], ['a', None, '$v'], ['a', None, ABSENT],
                 ['$$REMOVE', 'a', '$v']]
    expressions = []
    for op, args in product(OPERATORS, arguments):
        inner = expression(op, *args)
        expressions += [inner, {'$concat': [inner, divide]}, {'$trim': {'input': inner, 'chars': divide}},
            {'$indexOfBytes': [inner, divide]}, {'$indexOfCP': [inner, divide]},
            {'$replaceOne': {'input': 1, 'find': inner, 'replacement': divide}},
            {'$add': [inner, divide]}, {'$subtract': [inner, divide]}, {'$round': [inner, divide]},
            expression('$regexFind', inner, 'a', divide),
            expression('$regexFind', 'a', inner, divide),
            expression('$regexMatch', 'a', inner, divide)]
    return run(addresses, client, 'expression_regex_nested',
        [case(expr, mode, value_index(value)) for value, expr, mode in
         product(['abcabc', None, 1], expressions, MODES)])
