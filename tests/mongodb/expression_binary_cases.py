"""Subtraction, division, decimal rounding and executor behavior on MongoDB 8.0."""
from itertools import product
import random
import struct

from bson import BSON, Decimal128, Int64
from bson.codec_options import DatetimeConversion
from bson.datetime_ms import DatetimeMS
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_math_cases import DateDatabase, group_math
from expression_quantile_cases import read_expression
from group_n_cases import traced

OPERATORS = ['$subtract', '$divide']
PARSER_OPERANDS = [None, True, 0, 1.5, 'x', [], [1], [1, 2], [1, 2, 3], {}, {'x': 1},
    '$v', '$missing', '$$REMOVE', '$$UNKNOWN', '$', {'$literal': [1, 2]}, {'$size': 1},
    {'$bad': 1}, [1, {'$size': 1}], [{'$bad': 1}, {'$size': 1}],
    [{'$size': 1}, {'$bad': 1}], [None, True], [True, None],
    [None, {'$size': '$v'}], [{'$size': '$v'}, None],
    [{'$size': '$v'}, {'$arrayElemAt': [1, 0]}], [{'$arrayElemAt': [1, 0]}, {'$size': '$v'}]]
VALUES = [None, True, 0, 1, -1, 2147483647, Int64(2**63-1), Int64(-2**63),
    Int64(2**53+1), 0., -0., .5, 1.5, -2.5, float('nan'), -float('nan'),
    float('inf'), float('-inf'), Decimal128('1.00'), Decimal128('3.00'),
    Decimal128('0.00'), Decimal128('-0.00'), Decimal128('NaN'), Decimal128('-NaN'),
    Decimal128('Infinity'), Decimal128('1E-6176'), Decimal128('1E+6144'),
    Decimal128('.5'), Decimal128('2.5'), 'x', [], {}, DatetimeMS(0),
    DatetimeMS(2**63-1), DatetimeMS(-2**63)]


def expression_binary_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_binary_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def compare_pairs(addresses, client, name, pairs):
    modes = ['aggregate', 'projection', 'literal', 'literal_projection', 'group', 'classic']
    cases = list(product(range(len(pairs)), OPERATORS, modes))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection[name])
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, mode in cases:
                left, right = pairs[index]
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'a': left, 'b': right})
                    previous = index
                expr = {op: [{'$literal': left}, {'$literal': right}] if mode.startswith('literal') else ['$a', '$b']}
                if mode in ['group', 'classic']:
                    actual.append(group_math(db, expr, mode == 'classic', 'first'))
                else:
                    actual.append(read_expression(db, expr, 'projection' if 'projection' in mode else 'aggregate'))
            compare(actual, expected, [(pairs[index], op, mode) for index, op, mode in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_binary_values(addresses, client):
    return compare_pairs(addresses, client, 'expression_binary_values', list(product(VALUES, VALUES)))


def expression_binary_precision(addresses, client):
    decimal = Decimal128
    pairs = []
    for value, divisor in product(['1', '5', '15', '25', '9999999999999999999999999999999999'], ['2', '3', '7', '10']):
        for exponent in [-6176, -6175, 0, 6111]:
            pairs.append((decimal(f'{value}E{exponent}'), decimal(divisor)))
    for value in [.1, .2, 1.2345678901234567, 5e-324, 1.7976931348623157e308]:
        for other in [decimal('1.00'), decimal('.1'), decimal('1E-6176'), decimal('1E6144')]:
            pairs.extend([(value, other), (other, value)])
    for value in ['9223372036854775807.4', '9223372036854775807.5',
                  '-9223372036854775808.5', '-9223372036854775808.6']:
        for date in [DatetimeMS(0), DatetimeMS(2**63-1), DatetimeMS(-2**63)]:
            pairs.append((date, decimal(value)))
    rng = random.Random(80128)
    for _ in range(100):
        pair = []
        for _ in range(2):
            coefficient = rng.randrange(-10**34+1, 10**34)
            exponent = rng.choice([-6176, -6175, -50, -10, -1, 0, 1, 50, 6110, 6111])
            pair.append(decimal(f'{coefficient}E{exponent}'))
        pairs.append(pair)
    return compare_pairs(addresses, client, 'expression_binary_precision', pairs)


def expression_binary_nan_payloads(addresses, client):
    doubles = [struct.unpack('<d', struct.pack('<Q', (sign << 63) | 0x7ff0000000000000
               | (quiet << 51) | payload))[0]
               for sign, quiet, payload in product([0, 1], [0, 1], [1, (1 << 51)-1])]
    decimals = [Decimal128.from_bid(((sign << 127) | (31 << 122) | (signaling << 121) | payload).to_bytes(16, 'little'))
                for sign, signaling, payload in product([0, 1], [0, 1], [3, 10**33-1])]
    return compare_pairs(addresses, client, 'expression_binary_nan_payloads', list(product(doubles+decimals, doubles+decimals)))


def order_operands():
    errors = [{'$divide': ['$v', 0]}, {'$subtract': ['$v', 'x']}, {'$add': ['$v', True]}]
    pairs = [[x, y] for x, y in product(errors, errors) if x != y]
    for nullish, error in product([None, '$$REMOVE', '$missing'], errors):
        pairs.extend([[nullish, error], [error, nullish]])
    pairs += [[None, '$v'], ['$v', None], ['$v', 2], ['$$REMOVE', '$v'],
              ['$v', '$$REMOVE'], ['$missing', '$v'], ['$v', '$missing']]
    return pairs


def expression_binary_order(addresses, client):
    expressions = [{op: operands} for op, operands in product(OPERATORS, order_operands())]
    reads = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty'], [0, 101]))
    groups = list(product(expressions, [False, True], ['key', 'first', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_binary_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in reads]
            actual += [group_math(db, expr, classic, where) for expr, classic, where in groups]
            compare(actual, expected, reads+groups)
            expected = actual
            connection.drop_database(db.name)
    return len(reads)+len(groups)


def expression_binary_optimization(addresses, client):
    operands = [[1, 0], [1, True], [None, {'$size': '$v'}], [{'$size': '$v'}, None],
                [None, {'$divide': [1, 0]}], [{'$divide': [1, 0]}, None],
                [{'$divide': ['$v', 0]}, {'$subtract': [1, 'x']}],
                [{'$subtract': [1, 'x']}, {'$divide': ['$v', 0]}],
                ['$v', {'$subtract': [2, 1]}], [{'$subtract': [2, 1]}, '$v']]
    expressions = []
    for op, operand in product(OPERATORS, operands):
        expr = {op: operand}
        expressions.extend([expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}])
    cases = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_binary_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_binary_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        [['$a', '$b'], ['$v', 0], ['$v', True], ['$missing', 2], ['$$REMOVE', '$v'],
         [None, {'$size': '$v'}], [{'$size': '$v'}, None], [1, 2, 3],
         [{'$divide': ['$v', 0]}, {'$subtract': ['$v', 'x']}], [1, {'$size': 1}]])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': 3, 'a': Decimal128('4.00'), 'b': 2},
            {'_id': 1, 'v': [], 'a': 1, 'b': 0}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_binary_updates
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


def expression_binary_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, [['$v', 2], ['$x', 2], [2, '$x'], ['$x', '$v']], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_binary_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': 7} for i, value in enumerate([0, 1, -1, None])])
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


def expression_binary_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: ['$$x', 2]}, {'x': 3}),
                  ('$$r', {'x': 3, 'r': {op: ['$$x', 2]}}),
                  ('$$r', {'r': {op: [1, 2, 3]}}), ('$$r', {'r': {op: [1, '$v']}}),
                  ('$$r', {'r': {op: [1, 0]}}),
                  ({'$percentile': {'input': [0, 1], 'p': [{op: [1, 2]}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_binary_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
