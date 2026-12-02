"""Remainder, rounding and truncation against MongoDB 8.0."""
from itertools import product
import random
import struct

from bson import BSON, Decimal128, Int64
from bson.codec_options import DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_binary_cases import PARSER_OPERANDS, VALUES, order_operands
from expression_math_cases import DateDatabase, group_math
from expression_unary_cases import VALUES as SPECIAL_VALUES
from expression_quantile_cases import read_expression
from group_n_cases import traced

OPERATORS = ['$mod', '$round', '$trunc']
PRECISIONS = [None, False, True, -21, -20, -19, -1, 0, 1, 19, 34, 99, 100, 101,
              Int64(2**63-1), Int64(-2**63), 0., 1., .5, float('nan'), float('inf'),
              Decimal128('NaN'), Decimal128('1.00'), 'x', [], {}]


def expression_round_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_round_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def compare_pairs(addresses, client, name, operators, pairs):
    modes = ['aggregate', 'projection', 'literal', 'literal_projection', 'group', 'classic']
    cases = list(product(range(len(pairs)), operators, modes))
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
            compare(actual, expected, [(BSON.encode({'a': pairs[index][0], 'b': pairs[index][1]}).hex(), op, mode)
                                      for index, op, mode in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_mod_values(addresses, client):
    return compare_pairs(addresses, client, 'expression_mod_values', ['$mod'], list(product(VALUES, VALUES)))


def expression_round_values(addresses, client):
    values = VALUES + [-2147483648, 2147483646, -2147483646, .05, 4.56]
    return compare_pairs(addresses, client, 'expression_round_values', ['$round', '$trunc'], list(product(values, PRECISIONS)))


def expression_mod_precision(addresses, client):
    pairs = list(product(SPECIAL_VALUES, [3., Decimal128('3.00'), Decimal128('1E-6176')]))
    rng = random.Random(8039)
    for _ in range(100):
        pair = []
        for _ in range(2):
            coefficient = rng.randrange(-10**34+1, 10**34)
            exponent = rng.choice([-6176, -6175, -34, -1, 0, 1, 34, 6111])
            pair.append(Decimal128(f'{coefficient}E{exponent}'))
        pairs.append(pair)
        pairs.append([struct.unpack('<d', rng.getrandbits(64).to_bytes(8, 'little'))[0], pair[1]])
    nans = SPECIAL_VALUES[58:78]
    pairs += list(product(nans, nans))
    return compare_pairs(addresses, client, 'expression_mod_precision', ['$mod'], pairs)


def expression_round_precision(addresses, client):
    values = [.05, .15, .25, .35, -.05, -.15, -.25, 4.56, -4.56,
              -2147483648, -2147483647, 2147483647, Int64(-2**63), Int64(2**63-1)]
    values += [Decimal128(x) for x in ['0.05', '0.15', '-0.05', '4.56', '-4.56',
                '9.999999999999999999999999999999999', '1E34', '-0E6111']]
    values += SPECIAL_VALUES[58:]
    pairs = list(product(values, [-20, -19, -10, -1, 0, 1, 2, 33, 34, 99, 100]))
    for precision in [Decimal128(x) for x in ['0.000000000000000000000000000000001',
                      '1.000000000000000000000000000000001', '2147483647',
                      '2147483648', '-2147483649', '9223372036854775807.5',
                      '-9223372036854775808.5', 'Infinity', '-Infinity']]:
        pairs.append((1.5, precision))
    return compare_pairs(addresses, client, 'expression_round_precision', ['$round', '$trunc'], pairs)


def expression_round_default(addresses, client):
    cases = list(product(range(len(SPECIAL_VALUES)), ['$round', '$trunc'], ['scalar', 'array'], ['aggregate', 'projection', 'query', 'group', 'classic']))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_round_default)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, form, mode in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': SPECIAL_VALUES[index]})
                    previous = index
                expr = {op: ['$v'] if form == 'array' else '$v'}
                actual.append(group_math(db, expr, mode == 'classic', 'first') if mode in ['group', 'classic']
                              else read_expression(db, expr, mode))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_round_order(addresses, client):
    operands = order_operands() + [['x', {'$divide': ['$v', 0]}], ['$v', {'$divide': ['$v', 0]}],
                                  [None, {'$divide': [1, 0]}], ['$$REMOVE', {'$size': 1}]]
    expressions = [{op: operands} for op, operands in product(OPERATORS, operands)]
    reads = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty'], [0, 101]))
    groups = list(product(expressions, [False, True], ['key', 'first', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in reads]
            actual += [group_math(db, expr, classic, where) for expr, classic, where in groups]
            compare(actual, expected, reads+groups)
            expected = actual
            connection.drop_database(db.name)
    return len(reads)+len(groups)


def expression_round_optimization(addresses, client):
    expressions = []
    for op, operands in product(OPERATORS, [[1, True], [None, {'$size': '$v'}],
            [{'$size': '$v'}, None], [None, {'$divide': [1, 0]}],
            [{'$divide': [1, 0]}, None], ['$v', {'$subtract': [2, 1]}],
            [{'$subtract': [2, 1]}, '$v'], [Int64(2**63-1), -1]]):
        expr = {op: operands}
        expressions += [expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}]
    cases = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_round_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        [['$a', '$b'], ['$v', 0], ['$v', True], ['$missing', 2], ['$$REMOVE', '$v'],
         [None, {'$size': '$v'}], [{'$size': '$v'}, None], [1, 2, 3],
         [{'$divide': ['$v', 0]}, {'$subtract': ['$v', 'x']}], [1, {'$size': 1}]])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': 3, 'a': Decimal128('4.25'), 'b': 1}, {'_id': 1, 'v': [], 'a': 1, 'b': 0}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_updates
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


def expression_round_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, [['$v', 2], ['$x', 2], [2, '$x'], ['$x', '$v']], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_composition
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


def expression_round_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: ['$$x', 1]}, {'x': Decimal128('1.25')}),
                  ('$$r', {'x': 3, 'r': {op: ['$$x', 2]}}),
                  ('$$r', {'r': {op: [1, 2, 3]}}), ('$$r', {'r': {op: [1, '$v']}}),
                  ('$$r', {'r': {op: [1, 0]}}),
                  ({'$percentile': {'input': [0, 1], 'p': [{op: [1, 2]}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_round_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
