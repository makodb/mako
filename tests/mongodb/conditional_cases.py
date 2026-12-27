"""Boolean and conditional expressions in find projections and update pipelines."""
from datetime import datetime, timezone
from itertools import permutations, product
from hashlib import sha256

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from update_cases import outcome


def expression_cases():
    expressions = []
    values = [None, False, True, 0, 1, -1, 0.0, float('nan'), Decimal128('0'), Decimal128('NaN'),
              '', 'x', [], [1], {}, {'x': 1}, '$missing', '$a', '$$REMOVE',
              -0.0, Decimal128('-0'), Decimal128('1E-6176'), Decimal128('-1E-6176'),
              Decimal128('Infinity'), Int64(0), Int64(2**63-1), float('inf'),
              {'$literal': Binary(b'')}, {'$literal': Regex('')},
              {'$literal': ObjectId('000000000000000000000000')},
              {'$literal': Timestamp(0, 0)}, {'$literal': datetime(1970, 1, 1, tzinfo=timezone.utc)},
              {'$literal': MinKey()}, {'$literal': MaxKey()}, {'$literal': Code('')},
              {'$literal': Code('x', {'x': 1})}]

    for name in ['$and', '$or', '$not']:
        for value in values:
            for argument in [value, [value], [value, False], [False, value], []]:
                expressions.append({name: argument})
    for value in values:
        for expression in [
            {'$cond': [value, 'yes', 'no']},
            {'$cond': {'if': value, 'then': 'yes', 'else': 'no'}},
            {'$ifNull': [value, 'fallback']},
            {'$ifNull': [value, '$missing', 'last']},
            {'$switch': {'branches': [{'case': value, 'then': 'yes'}], 'default': 'no'}},
            {'$switch': {'branches': [{'case': value, 'then': 'yes'}]}},
        ]:
            expressions.append(expression)
    for expression in [
        {'$cond': None}, {'$cond': []}, {'$cond': [1]}, {'$cond': [1, 2]}, {'$cond': [1, 2, 3, 4]},
        {'$cond': {}}, {'$cond': {'then': 1, 'else': 2}}, {'$cond': {'if': 1, 'else': 2}},
        {'$cond': {'if': 1, 'then': 2}}, {'$cond': {'if': 1, 'then': 2, 'else': 3, 'extra': 4}},
        {'$ifNull': []}, {'$ifNull': [1]}, {'$ifNull': None},
        {'$switch': None}, {'$switch': {}}, {'$switch': {'branches': []}},
        {'$switch': {'branches': [{}]}}, {'$switch': {'branches': [{'case': 1}]}},
        {'$switch': {'branches': [{'then': 1}]}}, {'$switch': {'branches': [None]}},
        {'$switch': {'branches': [{'case': 1, 'then': 2, 'extra': 3}]}},
        {'$cond': [True, 1, {'$slice': [1, 1]}]}, {'$cond': [False, {'$slice': [1, 1]}, 1]},
        {'$ifNull': [1, {'$slice': [1, 1]}]}, {'$or': [True, {'$slice': [1, 1]}]},
        {'$and': [False, {'$slice': [1, 1]}]},
    ]:
        expressions.append(expression)

    bad = {'$slice': [1, 1]}
    bad2 = {'$slice': [[1], 'x']}
    parsebad = {'$unknown': 1}
    dynamic = {'$slice': ['$a', 1]}
    for operator in ['$and', '$or']:
        for values in permutations([dynamic, False, True]):
            expressions.append({operator: list(values)})
        for value, nested in product([False, True],
                                     [bad, dynamic, {operator: [bad, '$a']}, {operator: [dynamic, '$a']}]):
            expressions.extend([{operator: [value, nested]}, {operator: [nested, value]}])
    for operator, argument in product(['$not', '$ifNull', '$cond'],
                                      [[parsebad], [parsebad, 1], [1, 2, 3, parsebad], {'other': parsebad}]):
        expressions.append({operator: argument})
    for fields in permutations([('if', parsebad), ('then', 1), ('extra', 1)]):
        expressions.append({'$cond': dict(fields)})
    for value in [None, [], {}, 1, 'x']:
        expressions.append({'$switch': {'branches': value}})
    for fields in permutations([('branches', [{'case': 1, 'then': 1}]), ('default', parsebad), ('extra', 1)]):
        expressions.append({'$switch': dict(fields)})
    for fields in permutations([('case', parsebad), ('then', 1), ('extra', 1)]):
        expressions.append({'$switch': {'branches': [dict(fields)]}})
    for case, then, default in product([False, True, '$a', bad], [1, bad, bad2], [None, 1, bad, bad2]):
        spec = {'branches': [{'case': case, 'then': then}]}
        if default is not None:
            spec['default'] = default
        expressions.append({'$switch': spec})
    for case, second in product([False, True, '$a'], [bad, bad2, dynamic]):
        expressions.extend([
            {'$switch': {'branches': [{'case': case, 'then': 1}, {'case': True, 'then': second}], 'default': bad2}},
            {'$switch': {'branches': [{'case': case, 'then': second}, {'case': True, 'then': 1}]}},
        ])
    for case, result in product([False, True, '$a', '$missing'],
                                ['$missing', '$$REMOVE', None, [], {}, Int64(3), Decimal128('3.00')]):
        expressions.extend([
            {'$cond': [case, result, '$missing']},
            {'$ifNull': [case, result]},
            {'$switch': {'branches': [{'case': case, 'then': result}], 'default': '$$REMOVE'}},
        ])
    # A true switch branch discards later cases and results during optimization.
    for tail in [bad, parsebad, dynamic, '$missing']:
        expressions.append({'$switch': {'branches': [
            {'case': True, 'then': 1}, {'case': tail, 'then': bad2}]}})
    return expressions


def conditional_cases(addresses, client):
    expressions = expression_cases()
    cases = list(product([None, {'_id': 1}, {'_id': 1, 'a': False}, {'_id': 1, 'a': 2}], expressions))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.conditional_compatibility
            raw = database.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual, differences = [], []
            for index, (row, expression) in enumerate(cases):
                database.rows.delete_many({})
                if row is not None:
                    database.rows.insert_one(row)
                try:
                    found = [value.raw for value in raw.find({}, {'result': expression}).batch_size(1)]
                except OperationFailure as error:
                    found = ('command_error', error.code)
                reply = outcome(database, {'update': 'rows', 'updates': [
                    {'q': {}, 'u': [{'$set': {'result': expression}}]}]})
                result = found, reply, [value.raw for value in raw.find({})]
                if expected is not None and result != expected[index]:
                    differences.append((index, row, expression, result, expected[index]))
                actual.append(result)
            assert not differences, (len(differences), differences[:20])
            expected = actual
    return (2 * len(cases) + conditional_batch_cases(addresses, client)
            + conditional_resource_cases(addresses, client))


def conditional_batch_cases(addresses, client):
    source = [{'_id': 1, 'a': True}, {'_id': 2, 'a': False}, {'_id': 3, 'a': True}]
    bad = {'$slice': [1, 1]}
    expressions = [
        {'$cond': ['$a', 1, bad]},
        {'$cond': ['$a', '$missing', '$$ROOT']},
        {'$ifNull': ['$missing', '$a', bad]},
        {'$switch': {'branches': [{'case': '$a', 'then': '$$ROOT'}]}},
        {'$switch': {'branches': [{'case': '$a', 'then': 1}], 'default': bad}},
        {'$and': ['$a', {'$slice': ['$a', 1]}]},
        {'$or': ['$a', {'$slice': ['$a', 1]}]},
    ]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.conditional_batches
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for expression, ordered in product(expressions, [True, False]):
                db.rows.delete_many({})
                db.rows.insert_many(source)
                statements = [
                    {'q': {}, 'u': [{'$set': {'before': True}}, {'$set': {'result': expression}}], 'multi': True},
                    {'q': {}, 'u': [{'$set': {'after': True}}], 'multi': True},
                ]
                reply = outcome(db, {'update': 'rows', 'updates': statements, 'ordered': ordered})
                actual.append((reply, [value.raw for value in raw.find({}).sort('_id')]))
            # Runtime errors reached on getMore must close the cursor. batchSize
            # zero defers row evaluation but still performs find optimization.
            for expression, size in product(expressions, [0, 1]):
                db.rows.delete_many({})
                db.rows.insert_many(source)
                cursor = None
                replies = []
                try:
                    cursor = db.command({'find': 'rows', 'projection': {'result': expression},
                                         'sort': {'_id': 1}, 'batchSize': size})['cursor']
                    replies.extend(BSON.encode(value) for value in cursor['firstBatch'])
                    while cursor['id']:
                        cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                        replies.extend(BSON.encode(value) for value in cursor['nextBatch'])
                except OperationFailure as error:
                    replies.append(('command_error', error.code))
                    if cursor and cursor['id']:
                        try:
                            db.command({'getMore': cursor['id'], 'collection': 'rows'})
                        except OperationFailure as closed:
                            replies.append(('closed', closed.code))
                        else:
                            raise AssertionError('failed projection left a live cursor')
                actual.append(replies)
            if expected is not None:
                assert actual == expected, [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
            expected = actual
    return len(actual)


def conditional_resource_cases(addresses, client):
    big = ['$payload'] * 3
    expressions = [
        {'$and': [big]}, {'$or': [big]}, {'$not': [big]}, {'$cond': [big, 1, 0]},
        {'$switch': {'branches': [{'case': big, 'then': 1}]}},
        {'$cond': [False, big, 0]}, {'$ifNull': [1, big]},
        {'$slice': [big, 1]}, {'$ifNull': [big, 0]},
        {'$and': [{'$ifNull': [big, 0]}]},
        {'$and': [{'$cond': [True, big, 0]}]},
        {'$and': [{'$switch': {'branches': [{'case': True, 'then': big}]}}]},
    ]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.conditional_resources
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for expression in expressions:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'payload': 'p' * (8 * 1024 * 1024)})
                try:
                    result = [sha256(row.raw).hexdigest() for row in raw.find({}, {'_id': 0, 'result': expression})]
                except OperationFailure as error:
                    result = ('command_error', error.code)
                actual.append(result)
                reply = outcome(db, {'update': 'rows', 'updates': [
                    {'q': {}, 'u': [{'$replaceWith': {'_id': '$_id', 'result': expression}}]}]})
                actual.append((reply, [sha256(row.raw).hexdigest() for row in raw.find({})]))
            # Coercion does not materialize shared values, but array expression
            # memory checks still apply before a later stage reduces the result.
            for shape, depth in [('array', 24), ('array', 25), ('object', 80)]:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'a': 1})
                value = ['$a', '$a'] if shape == 'array' else {'x': '$a', 'y': '$a'}
                pipeline = [{'$set': {'a': value}}] * depth
                pipeline.append({'$replaceWith': {'_id': '$_id', 'result': {'$and': ['$a']}}})
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': pipeline}]})
                actual.append((reply, [row.raw for row in raw.find({})]))
            if expected is not None:
                assert actual == expected, [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
            expected = actual
    return len(actual)
