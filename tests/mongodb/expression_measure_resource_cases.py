"""Serialization boundaries for BSON size and scalar validation."""
from itertools import product
import struct

from bson import BSON
from aggregate_cases import compare
from expression_quantile_cases import read_expression
from group_n_cases import traced
from predicate_cases import raw_document

OPERATORS = ['$binarySize', '$bsonSize', '$tsSecond', '$tsIncrement']


def expression_measure_resources(addresses, client):
    cases = list(product(OPERATORS, ['object', 'array'], [3, 4, 5, 6, 8]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_resources
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x'*(1024*1024)})
            actual = []
            for op, kind, depth in cases:
                pair = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$set': {'v': pair}} for _ in range(depth)]
                actual.append(traced(db, pipeline + [{'$project': {'_id': 0, 'r': {op: '$v'}}}]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_depth(addresses, client):
    cases = list(product(['object', 'array'], [0, 170], ['object', 'array'],
                         [0, 29, 30, 31, 198, 199, 200, 201], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_depth
            connection.drop_database(db.name)
            actual, previous = [], None
            for stored, initial, kind, depth, wrap in cases:
                if (stored, initial) != previous:
                    value = 1
                    for _ in range(initial): value = {'a': value} if stored == 'object' else [value]
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': value})
                    previous = (stored, initial)
                pair = {'a': '$v'} if kind == 'object' else ['$v']
                pipeline = [{'$replaceWith': {'_id': 0, 'v': pair}} for _ in range(depth)]
                operand = {'z': '$v'} if wrap else '$v'
                actual.append(traced(db, pipeline + [{'$project': {'_id': 0, 'r': {'$bsonSize': operand}}}]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_size_boundaries(addresses, client):
    cases = list(product([16*1024*1024+16*1024, 125*1024*1024], [-1, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_size_boundaries
            connection.drop_database(db.name)
            actual = []
            for boundary, offset in cases:
                length = (boundary-272)//16
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'x'*length})
                pipeline = [{'$set': {'v': {'a': '$v', 'b': '$v'}}} for _ in range(4)]
                operand = {'large': '$v', 'pad': 'x'*(5+offset)}
                pipeline += [{'$project': {'_id': 0, 'r': {'$bsonSize': operand}}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_raw_types(addresses, client):
    # Raw BSON avoids the driver's encoding failure for binary subtype 255 and
    # preserves undefined, symbol and DBPointer values.
    values = [(6, b''), (14, struct.pack('<i', 3)+b'ab\0'),
              (12, struct.pack('<i', 3)+b'ns\0'+b'\0'*12),
              (5, struct.pack('<i', 1)+b'\x07\0'),
              (5, struct.pack('<i', 3)+b'\xffabc'),
              (5, struct.pack('<i', 7)+b'\x02'+struct.pack('<i', 3)+b'abc')]
    cases = list(product(range(len(values)), OPERATORS, ['field', 'literal', 'object'],
                         ['aggregate', 'projection', 'query']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_raw_types
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, form, mode in cases:
                tag, payload = values[index]
                if index != previous:
                    row = raw_document(b'\x10_id\0'+b'\0'*4+bytes([tag])+b'v\0'+payload)
                    db.rows.delete_many({}); db.rows.insert_one(row)
                    previous = index
                if form == 'literal':
                    literal = raw_document(bytes([tag])+b'$literal\0'+payload)
                    expr = raw_document(b'\x03'+op.encode()+b'\0'+literal.raw)
                else: expr = {op: {'v': '$v'} if form == 'object' else '$v'}
                actual.append(read_expression(db, expr, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_cached_depth(addresses, client):
    cases = list(product([198, 199], [0, 1, 2], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_cached_depth
            connection.drop_database(db.name)
            value = 1
            for _ in range(170): value = {'a': value}
            db.rows.insert_one({'_id': 0, 'v': value})
            actual = []
            for depth, accessed, wrap in cases:
                pipeline = [{'$replaceWith': {'_id': 0, 'v': {'a': '$v'}}} for _ in range(depth)]
                size = {'$bsonSize': {'z': '$v'} if wrap else '$v'}
                expression = {'$cond': [{'$isNumber': '$v'+'.a'*(depth+accessed)}, size, size]}
                actual.append(traced(db, pipeline+[{'$project': {'_id': 0, 'r': expression}}]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
