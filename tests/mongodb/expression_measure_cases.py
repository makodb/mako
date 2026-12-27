"""BSON size and timestamp component expressions against MongoDB 8.0."""
from itertools import product

from bson import BSON, Binary, Decimal128, Int64, Timestamp
from bson.codec_options import DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_math_cases import DateDatabase, group_math
from expression_quantile_cases import read_expression
from expression_unary_cases import VALUES as BASE_VALUES, PARSER_OPERANDS
from group_n_cases import traced

OPERATORS = ['$binarySize', '$bsonSize', '$tsSecond', '$tsIncrement']
VALUES = BASE_VALUES + [Timestamp(s, i) for s, i in product([0, 1, 2**31-1, 2**31, 2**32-1], repeat=2)]
VALUES += [Binary(bytes(range(16)), t) for t in [0, 1, 2, 3, 4, 5, 6, 8, 9, 128]]
VALUES += ['', 'cafétéria', '🙂', 'a\0b', {'x': 1}, {'x': Int64(1)}, {'a': [1, 'é', None]}, {'a': {'b': 1}}]


def expression_measure_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_measure_parser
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
                    db.rows.delete_many({}); db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': values[index]}], 'bypassEmptyTsReplacement': True})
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


def expression_measure_values(addresses, client):
    return compare_values(addresses, client, 'expression_measure_values', VALUES,
                          ['aggregate', 'projection', 'query', 'literal_aggregate', 'literal_projection', 'literal_query'])


def expression_measure_groups(addresses, client):
    return compare_values(addresses, client, 'expression_measure_groups', VALUES,
                          ['group', 'classic', 'group_key', 'classic_key', 'group_n', 'classic_n'])


def expression_measure_optimization(addresses, client):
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
            db = connection.expression_measure_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_group_composition(addresses, client):
    operands = [None, '$$REMOVE', '$missing', '$v', {'$add': [None, '$v']},
                {'$add': ['$$REMOVE', '$v']}, {'$subtract': [None, '$v']},
                {'$subtract': ['$v', None]}, {'$divide': [None, '$v']},
                {'$divide': ['$v', None]}, {'$cond': ['$v', None, 1]},
                {'$ifNull': ['$missing', None]}, {'$ceil': '$v'},
                {'$abs': '$v'}, {'$floor': '$v'}, {'$divide': ['$v', 0]}]
    values = [1, -1.5, None, 'x', {'a': 1}, Timestamp(0, 0), Timestamp(2**32-1, 2**32-1), Binary(b'x', 2)]
    cases = list(product(range(len(values)), OPERATORS, operands, [False, True], ['key', 'first', 'sum', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_group_composition
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, operand, classic, where in cases:
                if index != previous:
                    db.rows.delete_many({}); db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': values[index]}], 'bypassEmptyTsReplacement': True})
                    previous = index
                actual.append(group_math(db, {op: operand}, classic, where))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        ['$v', '$missing', '$$REMOVE', True, Int64(-2**63), {'$size': '$v'},
         {'$divide': ['$v', 0]}, {'$add': [None, '$v']}, [1, 2], {'$size': 1}])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': 'é'}, {'_id': 1, 'v': Timestamp(1, 2)}, {'_id': 2, 'v': {'x': 1}}, {'_id': 3}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_updates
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


def expression_measure_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', {'$subtract': ['$x', '$v']}], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': 7} for i, value in enumerate(['é', Timestamp(1, 2), {'a': 1}, None])])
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


def expression_measure_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [({op: '$$x'}, {'x': Decimal128('-1.25')}),
                  ('$$r', {'x': -1.25, 'r': {op: '$$x'}}),
                  ('$$r', {'r': {op: [1, 2]}}), ('$$r', {'r': {op: '$v'}}),
                  ('$$r', {'r': {op: Int64(-2**63)}}),
                  *[({op: '$$x'}, {'x': value}) for value in ['é', Timestamp(0, 0), {'a': 1}]],
                  ({'$percentile': {'input': [0, 1], 'p': [{op: -.5}], 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_measure_shared_intermediates(addresses, client):
    cases = list(product(OPERATORS, ['object', 'array'], [5, 8], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_measure_shared_intermediates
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
