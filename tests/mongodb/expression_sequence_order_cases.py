"""Three-argument evaluation and associative array folding."""
from itertools import product
from bson import Int64
from aggregate_cases import compare
from expression_sequence_cases import observe


def expression_sequence_range_order(addresses, client):
    operands = ['$a', '$v', '$missing', '$$REMOVE', None, False, 0, 5, .5, Int64(2**31),
                {'$divide': ['$a', 0]}, {'$subtract': ['$v', 'x']}]
    cases = list(product(operands, operands, operands,
                         ['aggregate', 'group', 'group_key', 'group_n', 'classic_n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_range_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2})
            actual = [observe(db, {'$range': [start, end, step]}, mode)
                      for start, end, step, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_folding(addresses, client):
    operands = [[], [1], [2, 3], None, False, '$missing', '$$REMOVE',
                {'$divide': ['$a', 0]}, {'$concatArrays': [None, '$v']},
                {'$concatArrays': ['$v', None]}]
    cases = list(product(operands, operands, range(4), ['aggregate', 'group', 'group_key', 'group_n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_folding
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [4, 5], 'a': 2})
            actual = []
            for left, right, shape, mode in cases:
                expressions = [
                    {'$concatArrays': [left, right, '$v']},
                    {'$concatArrays': [left, '$v', right]},
                    {'$concatArrays': ['$v', left, right]},
                    {'$concatArrays': [left, {'$concatArrays': ['$v', right]}]},
                ]
                actual.append(observe(db, expressions[shape], mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_array_order(addresses, client):
    operands = ['$a', '$v', '$missing', '$$REMOVE', {'$divide': ['$a', 0]}, {'$subtract': ['$v', 'x']}]
    cases = list(product(operands, operands, ['array', 'object'],
                         ['aggregate', 'group', 'group_key', 'group_n', 'classic_n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_array_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2})
            actual = [observe(db, {'$reverseArray': [[left, right] if shape == 'array' else [{'l': left, 'r': right}]]}, mode)
                      for left, right, shape, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
