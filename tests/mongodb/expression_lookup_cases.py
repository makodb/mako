"""Array truth tests, membership and index lookup against MongoDB 8.0."""
from itertools import product, permutations

from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from group_n_cases import traced
from comparison_cases import values as BSON_VALUES
from expression_quantile_cases import read_expression
from expression_sequence_cases import MODES, observe
from expression_unary_cases import PARSER_OPERANDS, VALUES as NUMERIC_VALUES

OPERATORS = ['$allElementsTrue', '$anyElementTrue', '$in', '$indexOfArray']
TRUTH = OPERATORS[:2]


def expression_lookup_parser(addresses, client):
    operands = PARSER_OPERANDS + [['$v', 1], ['$v', 1, 0], ['$v', 1, 0, 2],
        ['$v', 1, 0, 2, 3], [{'$bad': 1}, 1, 0, 2, 3],
        ['$v', '$$unknown', 0, 2, 3], ['$v', 1, {'$size': 1}, 2, 3]]
    cases = list(product(OPERATORS, operands, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_lookup_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [0, 1, 2, 1], 'n': 1})
            db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_truth(addresses, client):
    values = BSON_VALUES + [Decimal128(s) for s in ['-0.00', '0E-6176', '-1E-6176',
        'sNaN', '-NaN', '-sNaN', '1E6144', '-Infinity']]
    inputs = [formed for value in values for formed in [value, [value], [False, value],
                                                       [value, False], [[value]]]]
    cases = list(product(range(len(inputs)), TRUTH, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_truth
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                value = inputs[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': value}, upsert=True)
                    previous = index
                operand = {'$literal': value} if literal else '$v'
                actual.append(observe(db, {op: [operand]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_membership(addresses, client):
    numbers = [None, 0, 1, Int64(1), 1., Decimal128('1.00'), float('nan'), Decimal128('NaN'),
               Int64(2**53+1), float(2**53), '1', [], [1], {'a': 1}, {'a': Int64(1)},
               {'a': 1, 'b': 2}, {'b': 2, 'a': 1}]
    pairs = [(needle, [value]) for needle, value in product(numbers, repeat=2)]
    pairs += [(value, array) for value in BSON_VALUES
              for array in [[], [value], [None, value, value], [[value]]]]
    cases = list(product(range(len(pairs)), ['$in', '$indexOfArray'], [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_membership
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                needle, array = pairs[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'a': needle, 'v': array}, upsert=True)
                    previous = index
                haystack = {'$literal': array} if literal else '$v'
                operands = ['$a', haystack] if op == '$in' else [haystack, '$a']
                actual.append(observe(db, {op: operands}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_bounds(addresses, client):
    values = NUMERIC_VALUES + [Int64(2**31), Int64(2**32), Int64(2**32+1),
        Decimal128('2147483647'), Decimal128('2147483648'), Decimal128('-2147483649')]
    cases = list(product(range(len(values)), ['start', 'end'], [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_bounds
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, position, literal, mode in cases:
                value = values[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': [0, 1, 2, 1], 'a': 1, 'b': value}, upsert=True)
                    previous = index
                bound = {'$literal': value} if literal else '$b'
                operands = ['$v', '$a', bound] if position == 'start' else ['$v', '$a', 0, bound]
                actual.append(observe(db, {'$indexOfArray': operands}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_spans(addresses, client):
    cases = list(product([[], [1], [0, 1, 2, 1, 1]], [0, 1, 2, 3, 4, 5, 9],
                         [0, 1, 2, 3, 4, 5, 9], [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_spans
            connection.drop_database(db.name)
            actual, previous = [], None
            for array, start, end, literal, mode in cases:
                if array != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': array, 'a': 1}, upsert=True)
                    previous = array
                haystack = {'$literal': array} if literal else '$v'
                actual.append(observe(db, {'$indexOfArray': [haystack, '$a', start, end]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_order(addresses, client):
    operands = ['$v', '$a', '$missing', None, 1, [], {'$divide': ['$n', 0]}, {'$subtract': ['x', '$n']}]
    expressions = [{op: [a, b]} for op, a, b in product(['$in', '$indexOfArray'], operands, operands)]
    errors = operands[2:]
    for a, b in permutations(errors, 2):
        expressions += [{'$indexOfArray': ['$v', a, b]}, {'$indexOfArray': ['$v', '$a', a, b]}]
        expressions += [{op: [[a, b]]} for op in TRUTH]
    cases = list(product(expressions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [0, 1, 2, 1], 'a': 1, 'n': 1})
            actual = [observe(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_folding(addresses, client):
    expressions = [{'$indexOfArray': args} for args in product(
        [None, 1, [], [1], '$$REMOVE', '$v'],
        [1, '$a', {'$divide': ['$n', 0]}, {'$divide': [1, 0]}],
        [0, 1.5, '$missing', {'$divide': ['$n', 0]}, {'$divide': [1, 0]}])]
    seeds = [{'$allElementsTrue': [[False]]}, {'$anyElementTrue': [[True]]},
             {'$in': [1, [1]]}, {'$indexOfArray': [[1], 1]}]
    for seed in seeds:
        for wrapped in [seed, {'$cond': [True, 0, seed]}, {'$cond': [False, seed, 0]},
                        {'$and': [False, seed]}, {'$or': [True, seed]}]:
            expressions.append({'$add': [wrapped, {'$divide': ['$n', 0]}]})
    cases = list(product(expressions, MODES, ['rows', 'empty', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_folding
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [0, 1, 2, 1], 'a': 1, 'n': 1})
            db.create_collection('empty')
            actual = []
            for expr, mode, collection in cases:
                if mode in MODES[:3]: actual.append(read_expression(db, expr, mode, collection))
                else:
                    group = ({'_id': expr, 'r': {'$sum': 1}} if mode.endswith('_key') else
                             {'_id': {'v': '$v'}, 'r': {'$firstN': {'n': expr, 'input': '$v'}}}
                             if mode.endswith('_n') else {'_id': None, 'r': {'$first': expr}})
                    pipeline = ([{'$set': {'unused': 1}}] if mode.startswith('classic') else []) + [{'$group': group}]
                    actual.append(traced(db, pipeline, collection))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_lookup_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_lookup_raw
            connection.drop_database(db.name)
            actual = []
            for kind, nested, mode in cases:
                value = None if kind == 'undefined' else 'x'
                encoded = BSON.encode({'_id': 0, 'v': [value, 1, value] if nested else value})
                old, new = (b'\x0a', b'\x06') if kind == 'undefined' else (b'\x02', b'\x0e')
                for name in ([b'0\0', b'2\0'] if nested else [b'v\0']):
                    encoded = encoded.replace(old+name, new+name)
                db.rows.replace_one({'_id': 0}, RawBSONDocument(encoded), upsert=True)
                expressions = [{op: ['$v']} for op in TRUTH]
                for needle in ['$missing', None, {'$arrayElemAt': ['$v', 0]}, 'x', 1]:
                    expressions += [{'$in': [needle, '$v']}, {'$indexOfArray': ['$v', needle]}]
                actual.append([observe(db, expr, mode) for expr in expressions])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases) * 12
