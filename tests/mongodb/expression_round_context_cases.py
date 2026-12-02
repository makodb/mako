"""Rounding in group initializers and shared pipeline intermediates."""
from itertools import product

from bson import Decimal128, Int64

from aggregate_cases import compare
from group_n_cases import traced

OPERATORS = ['$mod', '$round', '$trunc']


def expression_round_group_context(addresses, client):
    numbers = [1, -1, .5, None, True, 'x', Decimal128('2.00'), Int64(2**63-1)]
    places = [1, -1, 0, None, True, 'x', Decimal128('1.0')]
    cases = list(product(range(len(numbers)), range(len(places)), OPERATORS, [False, True], ['key', 'first', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_group_context
            connection.drop_database(db.name)
            actual, previous = [], None
            for left, right, op, classic, where in cases:
                if (left, right) != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'a': numbers[left], 'b': places[right]})
                    previous = (left, right)
                expr = {op: ['$a', '$b']}
                group = ({'_id': expr, 'r': {'$sum': 1}} if where == 'key' else
                         {'_id': None, 'r': {'$first': expr}} if where == 'first' else
                         {'_id': {'a': '$a', 'b': '$b'}, 'r': {'$firstN': {'n': expr, 'input': '$a'}}})
                pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [{'$group': group}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_round_shared_intermediates(addresses, client):
    cases = list(product(OPERATORS, ['object', 'array'], [5, 8], [['$v', 1], [None, '$v'], ['$v', None]]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_shared_intermediates
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'x'*(1024*1024)})
            actual = []
            for op, kind, depth, operands in cases:
                pair = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$set': {'v': pair}} for _ in range(depth)]
                pipeline += [{'$project': {'_id': 0, 'r': {op: operands}}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
