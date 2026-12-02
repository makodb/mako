"""General group expressions, numeric state, cursors and driver counts against 8.0."""
from itertools import product
import random

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, Regex
from pymongo.errors import OperationFailure

from aggregate_cases import compare


def grouped(database, pipeline, collection='rows', batch=101, **options):
    rows = []
    try:
        cursor = database.command({'aggregate': collection, 'pipeline': pipeline,
                                   'cursor': {'batchSize': batch}, **options})['cursor']
        rows.extend(cursor['firstBatch'])
        while cursor['id']:
            cursor = database.command({'getMore': cursor['id'], 'collection': collection,
                                       'batchSize': max(batch, 1)})['cursor']
            rows.extend(cursor['nextBatch'])
    except OperationFailure as error:
        return ('error', error.code, error.details.get('codeName'))
    # Group and addToSet do not define output order. Fixtures name every set
    # accumulator "set" so only its array is normalized, never $push arrays.
    for row in rows:
        if 'set' in row:
            row['set'].sort(key=lambda value: BSON.encode({'v': value}))
    return ('rows', sorted(BSON.encode(row).hex() for row in rows))


def group_parser(addresses, client):
    operands = [None, False, True, 1, 1.5, 'x', [], {}, {'v': {'$sum': 1}},
                {'_id': None}, {'_id': '$v'}, {'_id': 1}]
    for field, value in product(['n', 'a.b', '$a', ''],
            [None, 1, [], {}, {'$unknown': 1}, {'$sum': 1}, {'$sum': 1, '$max': 1}, {'sum': 1}]):
        operands.append({'_id': None, field: value})
    for op, value in product(['$sum', '$count', '$first', '$last', '$min', '$max', '$avg', '$push', '$addToSet', '$mergeObjects'],
            [None, 0, 1, -1, [], [1], [1, 2], {}, {'x': 1}, {'$literal': 1},
             {'$size': 1}, '$v', '$missing', '$$REMOVE', '$$UNKNOWN']):
        operands.append({'_id': None, 'set' if op == '$addToSet' else 'n': {op: value}})
    for value in [None, 0, 1, '$v', '$missing', '$$REMOVE', [], ['$v', '$missing'], {},
                  {'v': '$v', 'm': '$missing'}, {'$literal': None}, {'$size': 1}]:
        operands.append({'_id': value, 'n': {'$sum': 1}})
    cases = list(product(operands, [0, 101], ['rows', 'missing']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i % 3} for i in range(7)] + [{'_id': 7}])
            results = [grouped(db, [{'$group': operand}], collection, batch)
                       for operand, batch, collection in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def numeric_inputs():
    values = [1, -1, 0, 0.1, -0.0, 1e16, -1e16, 1e308, -1e308,
              Int64(2**63-1), Int64(-2**63), Int64(2**53+1), Int64(0),
              float('nan'), float('inf'), float('-inf'),
              Decimal128('0.1'), Decimal128('-0.00'), Decimal128('1.1'),
              Decimal128('1E+34'), Decimal128('-1E+34'), Decimal128('1E-6176'),
              Decimal128('NaN'), Decimal128('Infinity'), Decimal128('-Infinity'),
              None, 'x', True, [], {}, [1, 2]]
    cases = [[value] for value in values]
    cases += [[Int64(2**63-1), 1, Int64(-(2**63-1))], [1e16, 1., -1e16],
              [1e16, 1, -1e16], [Int64(2**63-1), -float(2**63), 1],
              [Decimal128('1.1'), 0.1], [Decimal128('0.1'), 0.1, Int64(2**63-1)],
              [None, 'x', True, [], {}], [], [float('inf'), float('-inf')]]
    rng = random.Random(80038)
    for _ in range(300):
        cases.append([rng.choice(values) for _ in range(rng.randrange(2, 20))])
    return cases


def group_numbers(addresses, client):
    cases = numeric_inputs()
    operators = ['$sum', '$avg', '$min', '$max', '$first', '$last', '$count']
    expected = None
    labels = []
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_numbers
            connection.drop_database(db.name)
            results = []
            labels = []
            for values, classic in product(cases, [False, True]):
                db.rows.drop()
                if values:
                    db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(values)])
                for operator in operators:
                    pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [{'$group': {'_id': None,
                        'n': {operator: {} if operator == '$count' else '$v'}}}]
                    results.append(grouped(db, pipeline))
                    labels.append((operator, values, classic))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_constants(addresses, client):
    constants = [1, 0, -1, 2**31-1, Int64(2**63-1), Int64(-2**63),
                 0.1, -0.0, 1e308, float('nan'), float('inf'),
                 Decimal128('0.1'), Decimal128('-0.00'), Decimal128('NaN')]
    expressions = [expression for value in constants for expression in
                   [value, {'$literal': value}, {'$ifNull': [None, value]}]]
    cases = list(product(expressions, [1, 3, 20, 500], ['$sum', '$avg'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_constants
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i} for i in range(500)])
            results = [grouped(db, [{'$limit': count}] + ([{'$set': {'unused': 1}}] if classic else []) + [{'$group': {'_id': None, 'n': {operator: expression}}}])
                       for expression, count, operator, classic in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_values(addresses, client):
    values = [None, 0, Int64(0), -0.0, Decimal128('0.00'), 1, Int64(1), 1., Decimal128('1'),
              '', 'x', False, True, [], [1], [Int64(1)], [1, 2], [2, 1], {},
              {'a': 1}, {'a': Int64(1)}, {'a': 1, 'b': 2}, {'b': 2, 'a': 1},
              MinKey(), MaxKey(), Binary(b'abc'), Regex('x', 'i'), Code('x', {'a': 1}),
              float('nan'), Decimal128('NaN')]
    rows = [{'_id': i, 'v': value, 'k': i % 3, 'object': {'v': value}}
            for i, value in enumerate(values)] + [{'_id': 99}, {'_id': 100, 'v': None}]
    accumulators = {'n': {'$sum': 1}, 'sum': {'$sum': '$v'}, 'avg': {'$avg': '$v'},
                    'first': {'$first': '$v'}, 'last': {'$last': '$v'}, 'min': {'$min': '$v'},
                    'max': {'$max': '$v'}, 'push': {'$push': '$v'}, 'set': {'$addToSet': '$v'}}
    pipelines = []
    for key, expression in product([None, '$k', '$v', {'k': '$k', 'm': '$missing'}, ['$k', '$missing']],
                                   ['$v', '$missing', '$$REMOVE', '$$ROOT']):
        ops = {name: {next(iter(op)): expression} for name, op in accumulators.items()}
        ops['n'] = {'$count': {}}
        pipelines.append([{'$sort': {'_id': 1}}, {'$group': {'_id': key, **ops}}])
    pipelines += [
        [{'$group': {'_id': '$k', 'value': {'$mergeObjects': '$object'}}}],
        [{'$group': {'_id': '$k', 'n': {'$sum': 1}}}, {'$group': {'_id': None, 'total': {'$sum': '$n'}, 'groups': {'$count': {}}}}],
        [{'$group': {'_id': '$k', 'push': {'$push': '$v'}}}, {'$unwind': '$push'}, {'$group': {'_id': None, 'n': {'$count': {}}}}],
        [{'$limit': 7}, {'$group': {'_id': '$k', 'n': {'$sum': 1}}}, {'$sort': {'_id': 1}}, {'$skip': 1}, {'$limit': 1}],
        [{'$group': {'_id': None, 'n': {'$first': {'$size': '$v'}}}}],
    ]
    cases = list(product(pipelines, [0, 1, 101], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_values
            connection.drop_database(db.name)
            db.rows.insert_many(rows)
            results = [grouped(db, pipeline, batch=batch, allowDiskUse=disk) for pipeline, batch, disk in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_counts(addresses, client):
    queries = [{}, {'_id': 2}, {'_id': {'$gte': 7}}, {'a': 1}, {'a': {'$gt': 1}},
               {'a': {'$lt': 2, '$gt': 8}}, {'$or': [{'a': 1}, {'a': 3}]}, {'a': None}]
    cases = list(product(queries, [None, '_id_', 'candidate', {'$natural': -1}],
                         [{}, {'skip': 3}, {'limit': 4}, {'skip': 2, 'limit': 3}]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_counts
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': [i % 4, 10]} for i in range(240)])
            db.rows.create_index([('a', 1)], name='candidate')
            results = []
            for query, hint, options in cases:
                options = dict(options)
                if hint is not None: options['hint'] = hint
                results.append(db.rows.count_documents(query, **options))
            results += [db.missing.count_documents({}), db.rows.count_documents({'_id': -1})]
            compare(results, expected, cases + ['missing', 'no match'])
            expected = results
            connection.drop_database(db.name)
    return len(cases) + 2
