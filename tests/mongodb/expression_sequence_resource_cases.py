"""Exact default array-expression limits without serializing huge outputs."""
from itertools import product

from bson import Decimal128
from aggregate_cases import compare
from expression_math_cases import group_math
from group_n_cases import traced


def expression_sequence_concat_limits(addresses, client):
    # A shared string keeps the classic executor's physical allocation small.
    # 128 values use 2**31 - 128 bytes; padding str.length + 40 hits the limit.
    cases = list(product(['string', 'object'], ['concat', 'array'], [-1, 0, 1],
                         ['plain', 'null_first', 'null_last', 'error_last'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_concat_limits
            connection.drop_database(db.name)
            actual, previous = [], None
            for kind, constructor, offset, suffix, batch in cases:
                if kind != previous:
                    length = (2**31-1)//128 - (40 if kind == 'string' else 285)
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'x'*length})
                    previous = kind
                value = '$v' if kind == 'string' else {'v': '$v'}
                parts = [[value]]*128 + [['x'*(87+offset)]]
                if suffix == 'null_first': parts.insert(0, None)
                if suffix == 'null_last': parts.append(None)
                if suffix == 'error_last': parts.append({'$divide': ['$v', 0]})
                expr = {'$concatArrays': parts} if constructor == 'concat' else [
                    part[0] if isinstance(part, list) else part for part in parts]
                actual.append(traced(db, [{'$project': {'_id': 0, 'r': {'$isArray': [expr]}}}], batch=batch))
                if suffix == 'plain' and batch == 101:
                    failed = any('error' in response for response in actual[-1])
                    assert failed == (offset > 0), (kind, constructor, offset, actual[-1])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_range_limits(addresses, client):
    cases = list(product([False, True], [False, True], [-1, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_range_limits
            connection.drop_database(db.name)
            actual = []
            for decimal, newer, offset in cases:
                element_bytes = 9 if newer else 48 if decimal else 16
                last_valid = (100*1024*1024-25)//element_bytes - 1
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 0, 'v': Decimal128('0') if decimal else 0,
                                    'end': last_valid+offset})
                expr = {'$isArray': {'$range': ['$v', '$end']}}
                actual.append(group_math(db, expr, not newer, 'first'))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_object_limits(addresses, client):
    cases = list(product([-1, 0, 1], ['plain', 'error_first', 'error_last', 'missing_last'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_object_limits
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'x'*((2**31-1)//128-44)})
            actual = []
            for offset, suffix, batch in cases:
                fields = {f'k{index:03}': '$v' for index in range(128)}
                fields['pad'] = 'x'*(84+offset)
                if suffix == 'error_first': fields = {'error': {'$divide': ['$v', 0]}, **fields}
                if suffix == 'error_last': fields['error'] = {'$divide': ['$v', 0]}
                if suffix == 'missing_last': fields['missing'] = '$missing'
                actual.append(traced(db, [{'$project': {'_id': 0, 'r': {'$isArray': fields}}}], batch=batch))
                if suffix == 'plain' and batch == 101:
                    assert any('error' in response for response in actual[-1]) == (offset > 0), (offset, actual[-1])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_shared_intermediates(addresses, client):
    cases = list(product(['object', 'array'], [5, 8, 10], ['$concatArrays', '$reverseArray'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_shared_intermediates
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x'*(1024*1024)})
            actual = []
            for kind, depth, op, null in cases:
                pair = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$replaceWith': {'v': pair}} for _ in range(depth)]
                expr = {op: [None, ['$v']]} if null and op == '$concatArrays' else {op: [['$v']]}
                pipeline += [{'$project': {'_id': 0, 'r': {'$size': expr}}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
