"""Integer bitwise expressions against the pinned MongoDB 8.0 server."""
from itertools import product

from bson import BSON, Decimal128, Int64
from bson.codec_options import DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_math_cases import DateDatabase, group_math
from expression_quantile_cases import read_expression
from expression_unary_cases import VALUES, PARSER_OPERANDS
from expression_binary_cases import VALUES as PAIR_VALUES, order_operands
from expression_round_cases import compare_pairs
from group_n_cases import traced

OPERATORS = ['$bitAnd', '$bitOr', '$bitXor', '$bitNot']
NARY = OPERATORS[:3]


def expression_bitwise_parser(addresses, client):
    cases = list(product(OPERATORS, PARSER_OPERANDS, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_bitwise_parser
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


def expression_bitwise_values(addresses, client):
    return compare_values(addresses, client, 'expression_bitwise_values', VALUES,
                          ['aggregate', 'projection', 'query', 'literal_aggregate', 'literal_projection', 'literal_query'])


def expression_bitwise_groups(addresses, client):
    return compare_values(addresses, client, 'expression_bitwise_groups', VALUES,
                          ['group', 'classic', 'group_key', 'classic_key', 'group_n', 'classic_n'])


def expression_bitwise_optimization(addresses, client):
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
            db = connection.expression_bitwise_optimization
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_bitwise_group_composition(addresses, client):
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
            db = connection.expression_bitwise_group_composition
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


def expression_bitwise_updates(addresses, client):
    expressions = [{op: value} for op, value in product(OPERATORS,
        ['$v', '$missing', '$$REMOVE', True, Int64(-2**63), {'$size': '$v'},
         {'$divide': ['$v', 0]}, {'$add': [None, '$v']}, [1, 2], {'$size': 1}])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': Decimal128('-1.25')}, {'_id': 1, 'v': 'x'}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_updates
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


def expression_bitwise_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(OPERATORS, prefixes, ['$v', '$x', {'$subtract': ['$x', '$v']}], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_composition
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


def expression_bitwise_variables(addresses, client):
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
            db = connection.expression_bitwise_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_bitwise_shared_intermediates(addresses, client):
    cases = list(product(OPERATORS, ['object', 'array'], [5, 8], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_shared_intermediates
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


def expression_bitwise_pairs(addresses, client):
    return compare_pairs(addresses, client, 'expression_bitwise_pairs', NARY, list(product(PAIR_VALUES, PAIR_VALUES)))


def expression_bitwise_vectors(addresses, client):
    integers = [0, 1, -1, -2147483648, 2147483647, Int64(0), Int64(1), Int64(-1),
                Int64(2147483648), Int64(-2147483649), Int64(2**63-1), Int64(-2**63)]
    vectors = [[], integers, integers[::-1], [1]*99, [1]*100, [Int64(1)]*101]
    vectors += [[x, y, 0x55555555] for x, y in product(integers, integers)]
    cases = list(product(range(len(vectors)), NARY, ['aggregate', 'literal', 'group', 'classic']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_vectors
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, mode in cases:
                values = vectors[index]
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, **{f'v{i}': v for i, v in enumerate(values)}})
                    previous = index
                expr = {op: values if mode == 'literal' else [f'$v{i}' for i in range(len(values))]}
                actual.append(group_math(db, expr, mode == 'classic', 'first') if mode in ['group', 'classic']
                              else read_expression(db, expr))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_bitwise_folding(addresses, client):
    operands = order_operands() + [[0, None, '$v'], [None, 0, '$v'], ['x', None, '$v'],
        [None, 'x', '$v'], [0, '$v', 'x'], ['x', '$v', 0], ['$$REMOVE', 1, '$v'],
        [1, '$$REMOVE', '$v'], [None, {'$divide': ['$v', 0]}, 1]]
    expressions = []
    for op, parts in product(NARY, operands):
        expressions += [{op: parts}, {op: [1, {op: parts}, '$v']}, {op: [{op: parts}, None]}]
    cases = list(product(expressions, ['aggregate', 'projection', 'query'], ['rows', 'empty', 'missing'], [0, 101]))
    groups = list(product(expressions, [False, True], ['key', 'first', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_folding
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 2}); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch) for expr, mode, collection, batch in cases]
            actual += [group_math(db, expr, classic, where) for expr, classic, where in groups]
            compare(actual, expected, cases+groups)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)+len(groups)


def expression_bitwise_group_execution(addresses, client):
    expressions = []
    for op in OPERATORS:
        expr = {op: '$v'}
        expressions += [expr, {op: 1}, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}]
    errors = [{'$divide': ['$v', 0]}, {'$add': ['$v', 'x']}, {'$round': ['x', '$v']}]
    cases = list(product(expressions, errors, ['key', 'first', 'n'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_bitwise_group_execution
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = []
            for expr, error, where, batch in cases:
                group = ({'_id': expr, 'r': {'$first': error}} if where == 'key' else
                         {'_id': None, 'r': {'$first': expr}, 's': {'$first': error}} if where == 'first' else
                         {'_id': {'v': '$v'}, 'r': {'$firstN': {'n': expr, 'input': error}}})
                actual.append(traced(db, [{'$group': group}], batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
