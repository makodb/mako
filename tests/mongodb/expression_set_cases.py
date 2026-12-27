"""Set membership, BSON representatives, optimization and execution differences."""
from itertools import permutations, product

from bson import BSON, Binary, Decimal128, Int64, Regex
from bson.codec_options import CodecOptions, DatetimeConversion
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_math_cases import DateDatabase
from expression_quantile_cases import read_expression
from expression_sequence_cases import MODES, observe
from expression_unary_cases import PARSER_OPERANDS

OPERATORS = ['$setDifference', '$setEquals', '$setIntersection', '$setIsSubset', '$setUnion']
CODEC = CodecOptions(datetime_conversion=DatetimeConversion.DATETIME_AUTO)


def unordered_result(trace, mode, set_levels=1):
    """Only the direct set result has unspecified order; preserve nested arrays,
    duplicate counts, numeric BSON types, field order and cursor/error timing.

    https://www.mongodb.com/docs/v8.0/reference/expression/setunion/
    https://www.mongodb.com/docs/v8.0/reference/operator/aggregation/setintersection/
    """
    result = []
    for entry in trace:
        if len(entry) != 3:
            result.append(entry)
            continue
        phase, live, rows = entry
        normalized = []
        for encoded in rows:
            row = BSON(bytes.fromhex(encoded)).decode(codec_options=CODEC)
            key = '_id' if mode.endswith('_key') else 'r'
            if isinstance(row.get(key), list):
                if set_levels == 2:
                    # Only used for explicitly constructed sets of set results.
                    for value in row[key]:
                        if isinstance(value, list):
                            value.sort(key=lambda child: BSON.encode({'v': child}))
                row[key].sort(key=lambda value: BSON.encode({'v': value}))
            normalized.append(BSON.encode(row).hex())
        result.append((phase, live, sorted(normalized)))
    return result


def observed(db, expression, mode):
    return unordered_result(observe(db, expression, mode), mode)


def expression_set_parser(addresses, client):
    operands = PARSER_OPERANDS + [[1, 2, 3], ['$v', '$v'], ['$v', '$v', '$v']]
    cases = list(product(OPERATORS, operands, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_set_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2]}); db.create_collection('empty')
            actual = [unordered_result(read_expression(db, {op: operand}, mode, collection, batch), mode)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def value_pairs():
    pairs = [([], []), ([3, 1, 3], [1, 2]), ([1, 2], [3, 4]), (None, [1]), (1, None),
             (None, 1), (None, None), ([None], [None]), ([[1, 2], 3], [[1, 2], 4]),
             ([{'x': 1}], [{'x': 1.0}]), ([{'x': 1, 'y': 2}], [{'y': 2, 'x': 1}]),
             ([1, Int64(1), 1.0, Decimal128('1.00')], [Decimal128('1')]),
             ([1, 2, 3], [1.0]), ([1], [1.0, 2.0, 3.0]), ([1, 2], [1.0, 2.0]),
             ([1.0, 2.0], [1, 2]), ([0., -0., 0], [Decimal128('-0.00')]),
             ([float('nan'), Decimal128('NaN')], [Decimal128('-NaN')]),
             ([float('inf'), float('-inf')], [Decimal128('Infinity')]),
             ([Binary(b'abc'), Regex('x')], [Binary(b'abc'), Regex('x', 'i')])]
    pairs += [(value, [value]) for value in [False, True, 2.5, 'x', {}, [], [[1]], {'a': [1]}]]
    return pairs


def expression_set_values(addresses, client):
    pairs = value_pairs()
    cases = list(product(range(len(pairs)), OPERATORS, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = DateDatabase(connection.expression_set_values)
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                a, b = pairs[index]
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'a': a, 'b': b, 'v': a})
                    previous = index
                args = [{'$literal': a}, {'$literal': b}] if literal else ['$a', '$b']
                actual.append(observed(db, {op: args}, mode))
            compare(actual, expected, [(pairs[index], op, literal, mode) for index, op, literal, mode in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_order(addresses, client):
    operands = ['$v', '$a', '$missing', '$$REMOVE', None, [], [9], False,
                {'$divide': ['$a', 0]}, {'$subtract': ['$v', 'x']}]
    cases = list(product(OPERATORS, operands, operands, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_order
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2})
            actual = [observed(db, {op: [a, b]}, mode) for op, a, b, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_folding(addresses, client):
    expressions = []
    for op, operand in product(OPERATORS, [None, True, '$missing', '$$REMOVE', '$v', [1],
                                         {'$divide': ['$a', 0]}, {'$size': 1}]):
        expressions += [{op: [operand, '$v']}, {op: ['$v', operand]}]
        for value in [{op: [operand, [1]]}, {op: [[1], operand]}]:
            expressions += [value, {'$cond': [True, 1, value]}, {'$ifNull': [1, value]}]
    for op in ['$setEquals', '$setIntersection', '$setUnion']:
        for args in permutations(['$v', [9], {'$divide': ['$a', 0]}]):
            expressions.append({op: list(args)})
    for op, a, b in product(['$setIntersection', '$setUnion'], [None, [1], '$missing', '$$REMOVE'], [None, [1], '$missing', '$$REMOVE']):
        expressions += [{op: [a, '$v', b]}, {op: ['$v', {op: [a, b]}]},
                        {op: [{op: ['$v', a]}, b]}]
    cases = list(product(expressions, MODES[:7], ['rows', 'empty'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_folding
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2}); db.create_collection('empty')
            actual = []
            for expr, mode, collection, batch in cases:
                if mode in MODES[:3]:
                    trace = read_expression(db, expr, mode, collection, batch)
                else:
                    from group_n_cases import traced
                    group = {'_id': expr, 'r': {'$sum': 1}} if mode.endswith('_key') else {'_id': None, 'r': {'$first': expr}}
                    pipeline = ([{'$set': {'unused': 1}}] if mode.startswith('classic') else []) + [{'$group': group}]
                    trace = traced(db, pipeline, collection, batch)
                actual.append(unordered_result(trace, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_execution(addresses, client):
    expressions = []
    for op, count in product(['$setEquals', '$setIntersection', '$setUnion'], [99, 100, 101, 102]):
        value = {op: ['$v'] * (count - 1) + [{'$divide': ['$a', 0]}]}
        expressions += [value, {'$cond': [True, {'$divide': ['$a', 0]}, value]},
                        {op: [[1]] * (count - 1) + ['$v']}]
    cases = list(product(expressions, ['group', 'classic', 'group_key', 'classic_key']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_execution
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2})
            actual = [observed(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_nested(addresses, client):
    pairs = [([3, 1, 3], [1, 3]), ([1, 2], [3, 4]), ([1, 2], [1., 2.]),
             ([[1, 2], 3], [3, [1, 2]]), ([], [1]), ([], [])]
    expressions = []
    for inner in ['$setUnion', '$setIntersection', '$setDifference']:
        left = {inner: ['$a', []] if inner != '$setIntersection' else ['$a', '$a']}
        right = {inner: ['$b', []] if inner != '$setIntersection' else ['$b', '$b']}
        for op in ['$eq', '$ne', '$cmp', '$lt', '$lte', '$gt', '$gte']:
            expressions += [{op: [left, right]}, {op: [[left], [right]]},
                            {op: [{'k': left}, {'k': right}]}]
        expressions += [{op: [[left], [right]]} for op in OPERATORS]
    cases = list(product(range(len(pairs)), expressions, MODES[:7]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_nested
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, expr, mode in cases:
                if index != previous:
                    a, b = pairs[index]
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'a': a, 'b': b})
                    previous = index
                actual.append(unordered_result(observe(db, expr, mode), mode, set_levels=2))
            compare(actual, expected, [(pairs[index], expr, mode) for index, expr, mode in cases])
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_set_matches(addresses, client):
    from pymongo.errors import OperationFailure
    expressions = [{'$setIsSubset': ['$missing', [1]]}, {'$setIsSubset': ['$a', [1]]},
                   {'$setEquals': ['$v', {'$divide': ['$a', 0]}, [9]]}]
    modes = ['find', 'count', 'delete', 'update', 'match', 'computed_match', 'project']
    cases = list(product(expressions, modes))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_set_matches
            connection.drop_database(db.name)
            actual = []
            for expr, mode in cases:
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': [1, 2], 'a': 2})
                query = {'$expr': expr}
                if mode == 'find': command = {'find': 'rows', 'filter': query}
                elif mode == 'count': command = {'count': 'rows', 'query': query}
                elif mode == 'delete': command = {'delete': 'rows', 'deletes': [{'q': query, 'limit': 1}]}
                elif mode == 'update': command = {'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'x': 1}}}]}
                else:
                    pipeline = ([{'$project': {'r': expr}}] if mode == 'project' else
                                ([{'$set': {'v': {'$concatArrays': ['$v', []]}, 'a': {'$add': ['$a', 0]}}}]
                                 if mode == 'computed_match' else []) + [{'$match': query}])
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {}}
                try:
                    reply = db.command(command)
                    actual.append({**({'rows': [BSON.encode(row).hex() for row in reply['cursor']['firstBatch']]}
                                      if 'cursor' in reply else {'n': reply['n']}),
                                   'errors': [(error['index'], error['code']) for error in reply.get('writeErrors', [])]})
                except OperationFailure as error:
                    actual.append({'code': error.code, 'name': error.details.get('codeName')})
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
