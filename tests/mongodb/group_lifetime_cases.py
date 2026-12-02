"""Group source ownership, evaluation order and memory limits."""
from itertools import product

from bson import BSON
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from group_cases import grouped


def group_cursors(addresses, client):
    cases = list(product(['plain', 'trial', 'transformed-trial'], [0, 1],
                         ['update', 'dropindex', 'delete', 'dropcollection'],
                         ['$sum', '$count', '$first', '$last', '$min', '$max', '$avg', '$push']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_cursors
            connection.drop_database(db.name)
            results = []
            for mode, first, action, operator in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'k': i % 3, 'v': 1} for i in range(240)])
                db.rows.create_index([('a', 1), ('b', -1)], name='candidate')
                pipeline = [] if mode == 'plain' else [{'$match': {'a': {'$lt': 2, '$gt': 8}}}]
                if mode == 'transformed-trial': pipeline.append({'$set': {'v': {'$ifNull': ['$v', 0]}}})
                pipeline += [{'$group': {'_id': '$k', 'n': {operator: {} if operator == '$count' else '$v'}}}, {'$sort': {'_id': 1}}]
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


def group_evaluation(addresses, client):
    prefixes = [[], [{'$set': {'unused': 1}}], [{'$project': {'v': 1}}],
                [{'$project': {'unused': 0}}], [{'$project': {'v': {'$ifNull': ['$v', []]}}}],
                [{'$unwind': '$a'}], [{'$skip': 1}], [{'$limit': 2}], [{'$sort': {'_id': 1}}]]
    cases = list(product(prefixes, ['$sum', '$avg', '$first', '$last', '$min', '$max', '$push', '$addToSet'], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': [1], 'a': [1]}, {'_id': 1, 'v': 1, 'a': [1]}, {'_id': 2, 'v': [1, 2], 'a': [1]}])
            results = [grouped(db, prefix + [{'$group': {'_id': None, 'n': {operator: {'$size': '$v'}}}}], batch=batch)
                       for prefix, operator, batch in cases]
            merge_cases = [prefix + [{'$group': {'_id': None, 'n': {'$mergeObjects': '$v'}}}] for prefix in prefixes]
            results += [grouped(db, pipeline) for pipeline in merge_cases]
            compare(results, expected, cases + merge_cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases) + len(merge_cases)


def group_memory(addresses, client):
    cases = list(product(['keys', 'push', 'set'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_memory
            connection.drop_database(db.name)
            # Keep individual writes below the wire-message and storage limits.
            for start in range(0, 140, 10):
                db.rows.insert_many([{'_id': i, 'key': str(i) + 'x' * (800 * 1024)} for i in range(start, start + 10)])
            results = []
            for kind, disk in cases:
                if kind == 'keys':
                    pipeline = [{'$group': {'_id': '$key', 'n': {'$count': {}}}}, {'$count': 'n'}]
                else:
                    pipeline = [{'$group': {'_id': None, 'values': {'$push' if kind == 'push' else '$addToSet': '$key'}}}, {'$project': {'_id': 0, 'n': {'$size': '$values'}}}]
                results.append(grouped(db, pipeline, allowDiskUse=disk))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
