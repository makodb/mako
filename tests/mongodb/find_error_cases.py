"""Exact cursor diagnostics across preparation, execution and reply-size limits."""
from itertools import product

from bson import Binary, Int64
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from write_reply_cases import summarize


def trace(db, opening, after_open=None):
    command = opening
    collection = opening.get('find', opening.get('aggregate'))
    result = []
    cursor_id = None
    for _ in range(200):
        try:
            response = db.command(command)
        except OperationFailure as error:
            result.append(summarize(error.details))
            if cursor_id:
                try:
                    db.command({'getMore': Int64(cursor_id), 'collection': collection, 'batchSize': 1})
                    result.append({'cursor_after_error': 'alive'})
                except OperationFailure as later:
                    result.append({'cursor_after_error': later.code})
            return result
        cursor = response['cursor']; cursor_id = cursor['id']
        result.append({'rows': cursor.get('firstBatch', cursor.get('nextBatch')), 'open': bool(cursor_id)})
        if not cursor_id:
            return result
        if after_open is not None:
            after_open()
            after_open = None
        command = {'getMore': Int64(cursor_id), 'collection': collection, 'batchSize': 1}
    raise AssertionError('cursor did not terminate')


def opening(kind, query, mode, expression, batch):
    projection = {'_id': 1, **({'r': expression} if mode == 'projection' else {})}
    if mode == 'query':
        query = {'$and': [query, {'$expr': {'$gt': [expression, 0]}}]}
    if kind == 'find':
        return {'find': 'rows', 'filter': query, 'projection': projection, 'batchSize': batch}
    return {'aggregate': 'rows', 'pipeline': [{'$match': query}, {'$project': projection}],
            'cursor': {'batchSize': batch}}


def context_errors(addresses, client, force_scan):
    cases = list(product(['uuid', 'divide'], ['projection', 'query'],
                         ['scan', 'natural', 'identifier', 'secondary', 'sort'],
                         [0, 1, 101], ['rows.nested', 'empty', 'missing']))
    if not force_scan:
        cases = [case for case in cases if case[1] == 'query' and case[2] == 'sort' and case[4] == 'rows.nested']
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.find_error_context; connection.drop_database(db.name)
            db['rows.nested'].insert_many([{'_id': i, 'k': i, 'n': 1 if i < 3 else 0,
                'v': Binary(b'a' * 16, 4) if i < 3 else Binary(b'x')} for i in [1, 2, 3]])
            db['rows.nested'].create_index('k'); db.create_collection('empty'); db.empty.create_index('k')
            actual = []
            for kind, mode, plan, batch, collection in cases:
                expression = {'$convert': {'input': '$v', 'to': 'string', 'format': 'uuid'}} if kind == 'uuid' else {'$divide': [1, '$n']}
                query = {'_id': {'$gt': 0}} if plan == 'identifier' else {}
                if mode == 'query': query['$expr'] = {'$ne': [expression, None]}
                command = {'find': collection, 'filter': query, 'projection': {'_id': 1,
                    **({'r': expression} if mode == 'projection' else {})}, 'batchSize': batch}
                if plan == 'natural': command['hint'] = {'$natural': 1}
                if plan == 'identifier': command['hint'] = {'_id': 1}
                if plan == 'secondary': command['hint'] = {'k': 1}
                if plan == 'sort':
                    command['sort'] = {'k': 1}
                    if force_scan: command['hint'] = {'$natural': 1}
                actual.append(trace(db, command))
            connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def find_error_context(addresses, client):
    return context_errors(addresses, client, True)


def find_error_auto_sort(addresses, client):
    """Pending automatic secondary sort plans; retain their error timing checks."""
    return context_errors(addresses, client, False)


def find_error_bounds(addresses, client):
    cases = list(product(['projection', 'query'], ['rows', 'rows.é'], [0, 1, 101], [0, 10], [-1, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.find_reply_bounds; connection.drop_database(db.name); actual = []
            for mode, collection, batch, subtype, delta in cases:
                context = (f'Executor error during find command: {db.name}.{collection}' if batch == 101
                           else 'Executor error during getMore') + ' :: caused by :: '
                overhead = 55 + len('ConversionFailure') + 119 + (subtype == 10) + len(context.encode())
                size = (16793600 - overhead) // 2 + delta
                rows = db[collection]; rows.delete_many({})
                rows.insert_many([{'_id': 1, 'v': Binary(b'a' * 16, 4)},
                                  {'_id': 2, 'v': Binary(b'a' * size, subtype)}])
                expression = {'$convert': {'input': '$v', 'to': 'string', 'format': 'uuid'}}
                command = {'find': collection, 'projection': {'_id': 1,
                    **({'r': expression} if mode == 'projection' else {})},
                    'batchSize': batch, 'hint': {'$natural': 1}}
                if mode == 'query': command['filter'] = {'$expr': {'$ne': [expression, None]}}
                actual.append(trace(db, command))
            connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def plan_errors(addresses, client, kind):
    cases = list(product(['projection', 'query'], ['identifier', 'identifier_hint', 'secondary', 'multikey'],
                         [0, 1, 101], [1, 90, 150]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (mode, plan, batch, bad) in enumerate(cases):
                db = connection[f'{kind}_error_plans_{index}']; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': i, 'a': [-i, i + 10] if plan == 'multikey' else i,
                    'b': i, 'n': 0 if i == bad else 1} for i in range(1, 151)])
                union = {'$or': [{'_id': {'$gte': 1, '$lt': 61}}, {'_id': {'$gte': 71, '$lt': 151}}]}
                query = {'$and': [union, {'_id': {'$lte': 150}}]} if plan.startswith('identifier') else (
                    {'a': {'$gt': 5, '$lt': 0}} if plan == 'multikey' else {'a': {'$gte': 1}})
                command = opening(kind, query, mode, {'$divide': [1, '$n']}, batch)
                if plan == 'identifier_hint': command['hint'] = '_id_'
                elif plan in ['secondary', 'multikey']:
                    db.rows.create_index([('a', 1), ('b', 1)], name='candidate'); command['hint'] = 'candidate'
                actual.append(trace(db, command)); connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def cache_errors(addresses, client, kind):
    cases = list(product(['projection', 'query'], [0, 1, 2, 3], [0, 101], [1, 90, 150]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (mode, warm, batch, bad) in enumerate(cases):
                db = connection[f'{kind}_error_cache_{index}']; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': i, 'n': 1} for i in range(1, 151)])
                union = {'$or': [{'_id': {'$gte': 1, '$lt': 61}}, {'_id': {'$gte': 71, '$lt': 151}}]}
                command = opening(kind, {'$and': [union, {'_id': {'$lte': 150}}]}, mode,
                                  {'$divide': [1, '$n']}, batch)
                warm_command = {**command, **({'batchSize': 1000} if kind == 'find' else {'cursor': {'batchSize': 1000}})}
                for _ in range(warm):
                    response = db.command(warm_command); assert not response['cursor']['id']
                db.rows.update_one({'_id': bad}, {'$set': {'n': 0}})
                actual.append(trace(db, command)); connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def find_error_plans(addresses, client):
    return plan_errors(addresses, client, 'find')


def find_error_cache(addresses, client):
    return cache_errors(addresses, client, 'find')


def aggregate_error_plans(addresses, client):
    return plan_errors(addresses, client, 'aggregate')


def aggregate_error_cache(addresses, client):
    return cache_errors(addresses, client, 'aggregate')
