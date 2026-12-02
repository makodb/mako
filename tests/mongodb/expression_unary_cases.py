"""Absolute value and directed rounding against the pinned MongoDB 8.0 server."""
from itertools import product
import random
import struct

from bson import BSON, Binary, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import DatetimeConversion
from bson.datetime_ms import DatetimeMS
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from arithmetic_cases import decimal_bits
from expression_math_cases import DateDatabase, group_math
from expression_quantile_cases import read_expression
from group_n_cases import traced

OPERATORS = ['$abs', '$ceil', '$floor']
PARSER_OPERANDS = [None, True, 0, 1.5, 'x', [], [1], [1, 2], {}, {'x': 1}, '$v',
    '$missing', '$$REMOVE', '$$UNKNOWN', '$', {'$literal': [1, 2]}, {'$size': 1},
    {'$bad': 1}, [1, {'$size': 1}], [{'$bad': 1}, {'$size': 1}],
    [{'$size': 1}, {'$bad': 1}], {'$cond': [True, 1, {'$size': 1}]},
    {'$divide': ['$v', 0]}, {'$subtract': ['$v', 'x']}, [{'$divide': ['$v', 0]}]]
VALUES = [None, True, 0, 1, -1, -2147483648, 2147483647, Int64(0), Int64(2**63-1),
    Int64(-2**63), 0., -0., .1, -.1, .5, -.5, 1.5, -1.5, 5e-324, -5e-324,
    1.7976931348623157e308, float('inf'), float('-inf'), 'x', [], [1], {}, DatetimeMS(0),
    Binary(b'x'), Timestamp(1, 2), Regex('a'), MinKey(), MaxKey(), ObjectId('000000000000000000000001')]
VALUES += [Decimal128(x) for x in ['0', '-0.00', '0E6111', '-0E-6176', '1.00', '-1.00',
    '.1', '-.1', '1.5', '-1.5', '1E-6176', '-1E-6176', '1E34', '-1E34', '1E33',
    '9999999999999999999999999999999999', '1E6144', '-1E6144', 'Infinity', '-Infinity',
    'NaN', '-NaN', 'sNaN', '-sNaN']]
VALUES += [struct.unpack('<d', struct.pack('<Q', (sign << 63) | 0x7ff0000000000000 | (quiet << 51) | payload))[0]
           for sign, quiet, payload in product([0, 1], [0, 1], [3, (1 << 51)-1])]
VALUES += [Decimal128.from_bid(((sign << 127) | (31 << 122) | (signaling << 121) | payload).to_bytes(16, 'little'))
           for sign, signaling, payload in product([0, 1], [0, 1], [3, 10**33-1, 10**33])]
VALUES += [decimal_bits(high, low) for high, low in [(0x3041ffffffffffff, 2**64-1),
                                                    (0x6c10000000000000, 3), (0x7800000000000000, 15)]]


def expression_unary_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_unary_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def compare_values(addresses, client, name, values, modes):
    cases = list(product(range(len(values)), OPERATORS, modes))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection[name])
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, mode in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': values[index]})
                    previous = index
                expr = {op: {'$literal': values[index]} if mode.startswith('literal') else '$v'}
                if mode in ['group', 'classic', 'group_key', 'classic_key', 'group_n', 'classic_n']:
                    actual.append(group_math(db, expr, mode.startswith('classic'),
                                             'key' if mode.endswith('_key') else 'n' if mode.endswith('_n') else 'first'))
                else:
                    actual.append(read_expression(db, expr, mode.removeprefix('literal_')))
            compare(actual, expected, [(BSON.encode({'v': values[index]}).hex(), op, mode) for index, op, mode in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_values(addresses, client):
    return compare_values(addresses, client, 'expression_unary_values', VALUES,
                          ['aggregate', 'projection', 'query', 'literal_aggregate', 'literal_projection', 'literal_query'])


def expression_unary_groups(addresses, client):
    return compare_values(addresses, client, 'expression_unary_groups', VALUES,
                          ['group', 'classic', 'group_key', 'classic_key', 'group_n', 'classic_n'])


def expression_unary_precision(addresses, client):
    rng = random.Random(8034)
    values = []
    for _ in range(100):
        coefficient = rng.randrange(-10**34+1, 10**34)
        exponent = rng.choice([-6176, -6175, -34, -33, -1, 0, 1, 33, 34, 6111])
        values.append(Decimal128(f'{coefficient}E{exponent}'))
        values.append(struct.unpack('<d', rng.getrandbits(64).to_bytes(8, 'little'))[0])
    for coefficient, exponent, negative in product([1, 10**33-1, 10**33, 10**34-1], [-34, -33, -1, 0, 1, 33, 34], [False, True]):
        values.append(Decimal128(f'{"-" if negative else ""}{coefficient}E{exponent}'))
    return compare_values(addresses, client, 'expression_unary_precision', values,
                          ['aggregate', 'literal_aggregate', 'group', 'classic'])


def expression_unary_optimization(addresses, client):
    operands = [True, Int64(-2**63), '$v', '$missing', '$$REMOVE', {'$size': 1},
                {'$size': '$v'}, {'$divide': [1, 0]}, {'$divide': ['$v', 0]},
                {'$add': [None, '$v']}, {'$subtract': [None, '$v']}]
    expressions = []
    for op, operand in product(OPERATORS, operands):
        expr = {op: operand}
        expressions.extend([expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}])
    cases = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_group_composition(addresses, client):
    operands = [None, '$$REMOVE', '$missing', '$v', {'$add': [None, '$v']},
                {'$add': ['$$REMOVE', '$v']}, {'$subtract': [None, '$v']},
                {'$subtract': ['$v', None]}, {'$divide': [None, '$v']},
                {'$divide': ['$v', None]}, {'$cond': ['$v', None, 1]},
                {'$ifNull': ['$missing', None]}, {'$ceil': '$v'},
                {'$abs': '$v'}, {'$floor': '$v'}, {'$divide': ['$v', 0]}]
    values = [1, -1.5, None, 'x']
    cases = list(product(range(len(values)), OPERATORS, operands, [False, True], ['key', 'first', 'sum', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_group_composition
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, operand, classic, where in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': values[index]})
                    previous = index
                actual.append(group_math(db, {op: operand}, classic, where))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        ['$v', '$missing', '$$REMOVE', True, Int64(-2**63), {'$size': '$v'},
         {'$divide': ['$v', 0]}, {'$add': [None, '$v']}, [1, 2], {'$size': 1}])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': Decimal128('-1.25')}, {'_id': 1, 'v': 'x'}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                pipeline = [{'$set': {'r': expr}}]
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': pipeline}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', {'$subtract': ['$x', '$v']}], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': 7} for i, value in enumerate([0, 1, -1.5, None])])
            actual = []
            for op, prefix, operand, batch in cases:
                expr = {op: operand}
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expr, 0]}}},
                                     {'$project': {'_id': 1, 'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: '$$x'}, {'x': Decimal128('-1.25')}),
                  ('$$r', {'x': -1.25, 'r': {op: '$$x'}}),
                  ('$$r', {'r': {op: [1, 2]}}), ('$$r', {'r': {op: '$v'}}),
                  ('$$r', {'r': {op: Int64(-2**63)}}),
                  ({'$percentile': {'input': [0, 1], 'p': [{op: -.5}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_unary_shared_intermediates(addresses, client):
    cases = list(product(OPERATORS, ['object', 'array'], [5, 8], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_unary_shared_intermediates
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'x'*(1024*1024)})
            actual = []
            for op, kind, depth, null in cases:
                pair = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$set': {'v': pair}} for _ in range(depth)]
                operand = {'$subtract': [None, '$v']} if null else '$v'
                pipeline += [{'$project': {'_id': 0, 'r': {op: operand}}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
