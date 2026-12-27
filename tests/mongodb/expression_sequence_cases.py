"""Array construction, reversal and integer sequences against MongoDB 8.0."""
from itertools import product

from bson import BSON, Binary, Decimal128, Int64, Timestamp
from bson.codec_options import DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_math_cases import DateDatabase, group_math
from expression_quantile_cases import read_expression
from expression_unary_cases import VALUES as BASE_VALUES, PARSER_OPERANDS
from group_n_cases import traced

OPERATORS = ['$concatArrays', '$reverseArray', '$range']
VALUES = BASE_VALUES + [[], [1], [1, 2], [None, 1], [[1, 2], [3]],
                       [{'x': 1}, Int64(2)], ['x', 'é'], [Binary(b'abc'), Timestamp(1, 2)]]
MODES = ['aggregate', 'projection', 'query', 'group', 'classic',
         'group_key', 'classic_key', 'group_n', 'classic_n']


def observe(db, expression, mode):
    if mode in MODES[3:]:
        return group_math(db, expression, mode.startswith('classic'),
                          'key' if mode.endswith('_key') else 'n' if mode.endswith('_n') else 'first')
    return read_expression(db, expression, mode)


def value_expressions(value):
    return [{'$reverseArray': value}] + [
        {'$concatArrays': args} for args in [[value], [[1], value], [value, [2]],
                                           [value, None], [None, value], [[1], value, [2]]]
    ] + [{'$range': args} for args in [[value, 4], [0, value], [0, 4, value]]]


def expression_sequence_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_sequence_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_values(addresses, client):
    cases = [(index, literal, slot, mode) for index, literal in product(range(len(VALUES)), [False, True])
             for slot, mode in product(range(10), MODES[:3] if literal else MODES)]
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_sequence_values)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, literal, slot, mode in cases:
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': VALUES[index]}],
                                'bypassEmptyTsReplacement': True})
                    previous = index
                expression = value_expressions({'$literal': VALUES[index]} if literal else '$v')[slot]
                actual.append(observe(db, expression, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_order(addresses, client):
    operands = ['$v', '$a', '$missing', '$$REMOVE', None, [], [1], False,
                {'$divide': ['$a', 0]}, {'$subtract': ['$v', 'x']},
                {'$concatArrays': ['$v', [3]]}, {'$concatArrays': [None, '$v']},
                {'$concatArrays': ['$v', None]}]
    expressions = []
    for left, right in product(operands, repeat=2):
        expressions += [{'$concatArrays': [left, right]}, {'$range': [left, right]},
                        {'$range': [left, 4, right]}]
    cases = list(product(expressions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2, 'b': 'bad'})
            actual = [observe(db, expression, mode) for expression, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_spans(addresses, client):
    endpoints = [-2**31, -20, -1, 0, 1, 20, 2**31-1]
    steps = [-2**31, -7, -1, 0, 1, 7, 2**31-1]
    triples = list(product(endpoints, endpoints, steps))
    triples += [(start, end, step) for start, end, step in [
        (0., 4., 1.), (Decimal128('-2.00'), Decimal128('3.00'), Decimal128('2.00')),
        (Int64(-2), Int64(3), Int64(2)), (0, -1, -2**31), (-2**31, 2**31-1, 2**31-1)]]
    modes = MODES[:7] + ['literal', 'literal_projection', 'literal_query']
    cases = list(product(range(len(triples)), modes))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_spans
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, mode in cases:
                start, end, step = triples[index]
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'a': start, 'b': end, 'c': step})
                    previous = index
                expression = {'$range': [{'$literal': v} for v in [start, end, step]]
                              if mode.startswith('literal') else ['$a', '$b', '$c']}
                actual.append(observe(db, expression, mode.replace('literal_projection', 'projection')
                                      .replace('literal_query', 'query').replace('literal', 'aggregate')))
            compare(actual, expected, [(triples[index], mode) for index, mode in cases]); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_optimization(addresses, client):
    operands = [None, True, '$v', '$missing', '$$REMOVE', {'$size': 1}, {'$size': '$v'},
                {'$divide': [1, 0]}, {'$divide': ['$v', 0]}]
    expressions = []
    for value in operands:
        for expression in [{'$reverseArray': value}, {'$concatArrays': [value, [1], [2], '$v']},
                           {'$concatArrays': ['$v', value, None]}, {'$range': [value, 4]},
                           {'$range': [0, 4, value]}]:
            expressions.extend([expression, {'$cond': [True, 1, expression]}, {'$ifNull': [1, expression]}])
    cases = list(product(expressions, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2]}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch)
                      for expr, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
