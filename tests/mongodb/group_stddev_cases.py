"""Standard-deviation accumulator results and cursor behavior against MongoDB 8.0."""
from itertools import product
import random
import struct

from bson import BSON, Decimal128, Int64
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from group_cases import grouped, numeric_inputs


OPERATORS = ['$stdDevPop', '$stdDevSamp']


def deviation_inputs():
    cases = numeric_inputs()
    cases += [[1, 2, 3], [Int64(2**63-1), Int64(2**63-2)],
              [0.0, -0.0], [1e308, 1e308], [1e-300, -1e-300],
              [Decimal128('1E+6144')], [Decimal128('-1E+6144'), 1],
              [Decimal128('1.000000000000000111022302462515654'), 1],
              [Decimal128('1.000000000000000111022302462515655'), 1],
              [Decimal128('4.940656458412465441765687928682214E-324'), 0]]
    nan_values = [struct.unpack('<d', struct.pack('<Q', bits))[0] for bits in
                  [0x7ff8000000000000, 0xfff8000000000000, 0x7ff8000000000001,
                   0xfff8000000000002, 0x7ff0000000000001]]
    nan_values += [Decimal128('NaN'), Decimal128('-NaN'), Decimal128('sNaN'),
                   Decimal128('-sNaN'), Decimal128.from_bid(((0x7c00000000000000 << 64) | 0x1234).to_bytes(16, 'little'))]
    cases += [[v] for v in nan_values] + [list(pair) for pair in product(nan_values, repeat=2)]
    cases += [[float('inf'), float('-inf'), v] for v in nan_values]
    cases += [[v, float('inf'), float('-inf')] for v in nan_values]
    rng = random.Random(8003802)
    for scale in [1e-300, 1e-50, 1, 1e16, 1e150, 1e300]:
        for _ in range(20):
            cases.append([scale * rng.uniform(-1, 1) for _ in range(rng.randrange(2, 40))])
    return cases


def group_stddev_numbers(addresses, client):
    cases = deviation_inputs()
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_stddev_numbers
            connection.drop_database(db.name)
            results, labels = [], []
            for values in cases:
                db.rows.drop()
                if values:
                    db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(values)])
                for operator, classic in product(OPERATORS, [False, True]):
                    prefix = [{'$sort': {'_id': 1}}]
                    if classic: prefix += [{'$set': {'unused': 1}}]
                    results.append(grouped(db, prefix + [{'$group': {'_id': None, 'n': {operator: '$v'}}}]))
                    labels.append((operator, values, classic))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_stddev_parser(addresses, client):
    operands = [None, False, True, 0, 1, 1.5, 'x', [], [1], [1, 2], {},
                {'x': 1}, {'$literal': [1, 2]}, {'$size': 1}, '$v', '$missing',
                '$$REMOVE', '$$UNKNOWN', {'$ifNull': ['$v', 3]}]
    cases = list(product(OPERATORS, operands, [False, True], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_stddev_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': 1}, {'_id': 1, 'v': [1, 2]}, {'_id': 2}])
            db.create_collection('empty')
            results = [grouped(db, ([{'$set': {'unused': 1}}] if classic else []) +
                              [{'$group': {'_id': None, 'n': {op: operand}}}], collection, batch)
                       for op, operand, classic, collection, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_stddev_pipelines(addresses, client):
    prefixes = [[], [{'$set': {'unused': 1}}], [{'$project': {'v': 1, 'k': 1}}],
                [{'$project': {'unused': 0}}], [{'$unwind': '$a'}], [{'$skip': 1}], [{'$limit': 1}]]
    expressions = ['$v', '$missing', '$$ROOT', '$$REMOVE', {'$literal': [1, 2]},
                   {'$size': '$a'}, {'$size': '$v'}, 3, Decimal128('0.1')]
    cases = list(product(prefixes, expressions, [None, '$k', {'k': '$k'}], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_stddev_pipelines
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'k': i % 3, 'v': i, 'a': list(range(i % 4))} for i in range(30)] + [{'_id': 30}])
            results = []
            for prefix, expression, key, batch in cases:
                pipeline = [{'$sort': {'_id': 1}}] + prefix + [{'$group': {'_id': key,
                    'pop': {'$stdDevPop': expression}, 'sample': {'$stdDevSamp': expression}}}]
                results.append(grouped(db, pipeline, batch=batch))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_stddev_cursors(addresses, client):
    cases = list(product(['plain', 'trial', 'transformed-trial'], [0, 1],
                         ['update', 'dropindex', 'delete', 'dropcollection'], OPERATORS))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_stddev_cursors
            connection.drop_database(db.name)
            results = []
            for mode, first, action, operator in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'k': i % 3, 'v': 1} for i in range(240)])
                db.rows.create_index([('a', 1), ('b', -1)], name='candidate')
                pipeline = [] if mode == 'plain' else [{'$match': {'a': {'$lt': 2, '$gt': 8}}}]
                if mode == 'transformed-trial': pipeline.append({'$set': {'v': {'$ifNull': ['$v', 0]}}})
                pipeline += [{'$group': {'_id': '$k', 'n': {operator: '$v'}}}, {'$sort': {'_id': 1}}]
                cursor = db.command({'aggregate': 'rows', 'pipeline': pipeline, 'hint': 'candidate',
                                     'cursor': {'batchSize': first}})['cursor']
                trace = [(bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']])]
                if action == 'update': db.rows.update_many({}, {'$set': {'v': 2}})
                elif action == 'delete': db.rows.delete_many({})
                elif action == 'dropcollection': db.rows.drop()
                else: db.rows.drop_index('candidate')
                try:
                    while cursor['id']:
                        cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                        trace.append((bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['nextBatch']]))
                except OperationFailure as error:
                    trace.append(('error', error.code, error.details.get('codeName')))
                results.append(trace)
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_stddev_memory(addresses, client):
    cases = [False, True]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_stddev_memory
            connection.drop_database(db.name)
            for start in range(0, 140, 10):
                db.rows.insert_many([{'_id': i, 'key': str(i) + 'x' * (800 * 1024),
                                      'samples': [1, 2, 3]} for i in range(start, start + 10)])
            pipeline = [{'$unwind': '$samples'}, {'$group': {'_id': '$key',
                'pop': {'$stdDevPop': '$samples'}, 'sample': {'$stdDevSamp': '$samples'},
                'ignored': {'$stdDevPop': '$key'}}}, {'$project': {'_id': 0}}]
            results = [grouped(db, pipeline, allowDiskUse=disk, batch=1) for disk in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
