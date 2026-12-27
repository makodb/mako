"""Unique-value allocation limits and large shared set intermediates."""
from itertools import product

from aggregate_cases import compare
from group_n_cases import traced


def expression_set_limits(addresses, client):
    cases = [(classic, offset, 'plain') for classic, offset in product([True, False], [-1, 0, 1])]
    cases += list(product([True, False], [1], ['duplicates', 'null_first', 'null_last', 'error_last']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_set_limits
            connection.drop_database(db.name)
            actual, previous = [], None
            for classic, offset, suffix in cases:
                # Each operand holds half the unique values, so neither array
                # constructor reaches the limit before the union does.
                payload = (2**31 - 1) // 256 - (112 if classic else 56)
                padding = 255 - (40 if classic else 14) + offset
                if (classic, padding) != previous:
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, 'v': 'x' * payload, 'pad': 'p' * padding, 'n': 1})
                    previous = (classic, padding)
                first = [[i, '$v'] for i in range(128)]
                second = [[i % 128 if suffix == 'duplicates' else i, '$v'] for i in range(128, 256)]
                operands = [first, second, ['$pad']]
                if suffix == 'null_first': operands.insert(0, '$missing')
                if suffix == 'null_last': operands.append('$missing')
                if suffix == 'error_last': operands.append({'$divide': ['$n', 0]})
                expr = {'$isArray': {'$setUnion': operands}}
                pipeline = ([{'$project': {'_id': 0, 'r': expr}}] if classic else
                            [{'$group': {'_id': None, 'r': {'$first': expr}}}])
                result = traced(db, pipeline)
                if suffix in ['plain', 'duplicates']:
                    failed = any('error' in entry for entry in result)
                    assert failed == (suffix == 'plain' and offset > 0), (classic, offset, suffix, result)
                actual.append(result)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_shared(addresses, client):
    cases = list(product(['object', 'array'], [5, 10, 20],
                         ['$setUnion', '$setIntersection', '$setDifference', '$setEquals', '$setIsSubset']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_shared
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x' * 1024})
            actual = []
            for kind, depth, op in cases:
                value = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$replaceWith': {'v': value}} for _ in range(depth)]
                expr = {op: [['$v', '$v'], ['$v']]}
                if op in ['$setUnion', '$setIntersection', '$setDifference']:
                    expr = {'$size': expr}
                pipeline += [{'$project': {'_id': 0, 'r': expr}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
