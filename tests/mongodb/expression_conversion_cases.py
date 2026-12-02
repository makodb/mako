"""Object/array conversion values, validation order and optimizer behavior."""
from itertools import product

from bson import BSON, Binary, Code, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_quantile_cases import read_expression
from expression_sequence_cases import MODES, observe
from expression_unary_cases import PARSER_OPERANDS
from group_n_cases import traced

OPERATORS = ['$objectToArray', '$arrayToObject']


def inputs():
    result = list(BSON_VALUES)
    for value in BSON_VALUES:
        result += [{'a': value}, [['a', value]], [{'k': 'a', 'v': value}], [{'v': value, 'k': 'a'}]]
    for key in ['', 'a.b', '$a', 'é', 'a\0b', 'a'*1024]:
        result += [[[key, 1]], [{'k': key, 'v': 1}]]
        if '\0' not in key: result.append({key: 1})
    result += [[], [[]], [['a']], [['a', 1, 2]], [[1]], [[1, 2]], [[1, 2, 3]],
        [{'k': 'a'}], [{'v': 1}], [{'a': 1, 'b': 2}], [{'k': 'a', 'v': 1, 'extra': 2}],
        [['a', 1], ['a', 2], ['b', 3], ['a', 4]],
        [{'k': 'a', 'v': 1}, {'k': 'b', 'v': 2}, {'k': 'a', 'v': 3}],
        [['a', None], ['a', 1]], [['a', 1], ['a', None]]]
    return result


def expression_conversion_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_conversion_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [['a', 1]], 'n': 1}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_values(addresses, client):
    values = inputs()
    cases = list(product(range(len(values)), OPERATORS, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_values
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                value = values[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': value}, upsert=True); previous = index
                operand = {'$literal': value} if literal else '$v'
                actual.append(observe(db, {op: [operand]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_shapes(addresses, client):
    elements = [[], ['a'], ['a', 1], ['a', 1, 2], [1], [1, 2], [1, 2, 3], ['a\0b', 1],
        {}, {'k': 'a'}, {'v': 1}, {'k': 'a', 'v': 1}, {'v': 1, 'k': 'a'}, {'k': 1, 'v': 1},
        {'k': 'a', 'v': 1, 'extra': 2}, None, 1]
    arrays = [[a, b] for a, b in product(elements, repeat=2)]
    cases = list(product(range(len(arrays)), [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_shapes
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, literal, mode in cases:
                value = arrays[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': value}, upsert=True); previous = index
                operand = {'$literal': value} if literal else '$v'
                actual.append(observe(db, {'$arrayToObject': [operand]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_computed(addresses, client):
    values = ['$missing', '$$REMOVE', '$$ROOT', None, {'$divide': ['$n', 0]}, {'$size': 1},
        [['a', '$missing']], [{'k': 'a', 'v': '$missing'}], [['a', 1], ['a', '$missing']],
        [{'k': 'a', 'v': 1}, {'k': 'a', 'v': '$missing'}], [{'k': '$missing', 'v': 1}],
        [['$missing', 1]], [['a', {'$divide': ['$n', 0]}]], [['a', {'$divide': [1, 0]}]],
        [['a', '$n'], ['b', '$v'], ['a', {'$add': ['$n', 1]}]],
        [{'k': 'a', 'v': '$n'}, {'v': '$v', 'k': 'b'}],
        {'x': '$missing', 'y': '$v'}, {'x': '$v', 'y': {'$divide': ['$n', 0]}}]
    cases = list(product(OPERATORS, values, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_computed
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': {'a': [1]}, 'n': 1})
            actual = [observe(db, {op: [value]}, mode) for op, value, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_folding(addresses, client):
    expressions = []
    for op, operand in product(OPERATORS, [None, 1, [], {}, '$missing', '$v', {'$size': 1},
            {'$divide': ['$n', 0]}, {'$divide': [1, 0]}, {'$add': [None, '$n']} ]):
        value = {op: [operand]}
        expressions += [value, {'$cond': [True, 1, value]}, {'$ifNull': [1, value]},
                       {'$setDifference': [value, {'$divide': ['$n', 0]}]}]
    cases = list(product(expressions, MODES, ['rows', 'empty', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_folding
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': [['a', 1]], 'n': 1})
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


def expression_conversion_roundtrip(addresses, client):
    values = inputs()
    cases = list(product(range(len(values)), OPERATORS, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_roundtrip
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, mode in cases:
                value = values[index]
                if index != previous:
                    db.rows.replace_one({'_id': 0}, {'_id': 0, 'v': value}, upsert=True); previous = index
                other = '$arrayToObject' if op == '$objectToArray' else '$objectToArray'
                actual.append(observe(db, {other: [{op: ['$v']}]}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_null_composition(addresses, client):
    nulls = [None, '$$REMOVE', '$missing', {'$add': [None, '$n']},
             {'$subtract': [None, '$n']}, {'$round': [None, '$n']},
             {'$concatArrays': [None, '$v']}, {'$setUnion': [None, '$v']}]
    expressions = []
    for op, operand in product(OPERATORS, nulls):
        value = {op: [operand]}
        expressions += [value, {'$arrayToObject': [{'$objectToArray': [value]}]},
                        {'$cond': ['$n', value, 1]}, {'$ifNull': [value, 1]},
                        {'$concatArrays': [value, {'$divide': ['$n', 0]}]},
                        {'$setDifference': [value, {'$divide': ['$n', 0]}]}]
    cases = list(product(expressions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_null_composition
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': [], 'n': 1})
            actual = [observe(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], ['value', 'array_key', 'object_key', 'array_value', 'object_value'], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_raw
            connection.drop_database(db.name)
            actual = []
            for kind, position, mode in cases:
                scalar = None if kind == 'undefined' else 'x'
                if position == 'value': value = scalar; name = b'v\0'
                elif position == 'array_key': value = [[scalar, 1]]; name = b'0\0'
                elif position == 'object_key': value = [{'k': scalar, 'v': 1}]; name = b'k\0'
                elif position == 'array_value': value = [['a', scalar]]; name = b'1\0'
                else: value = [{'k': 'a', 'v': scalar}]; name = b'v\0'
                encoded = BSON.encode({'_id': 0, 'v': value})
                old, new = (b'\x0a', b'\x06') if kind == 'undefined' else (b'\x02', b'\x0e')
                encoded = encoded.replace(old+name, new+name)
                db.rows.replace_one({'_id': 0}, RawBSONDocument(encoded), upsert=True)
                actual.append([observe(db, {op: ['$v']}, mode) for op in OPERATORS])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)*2
