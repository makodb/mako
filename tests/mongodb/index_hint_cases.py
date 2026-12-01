"""Hint parsing, actual scan selection, source caches and cursor exhaustion."""
from itertools import product
from bson import BSON, Decimal128
from aggregate_cases import compare, reply
from cursor_batch_cases import trace, continuation


def hint_values():
    return [None, {}, [], 1, 0, True, '', '_id_', '_ID_', 'missing', {'_id': 1},
            {'_id': 1.0}, {'_id': Decimal128('1')}, {'_id': True}, {'_id': -1},
            {'_id': 0}, {'_id': '1'}, {'_id': 1, 'x': 1}, {'_id': float('nan')},
            {'$natural': 1}, {'$natural': -1}]


def typed_hints(addresses, client):
    cases = list(product(['find', 'find_point', 'find_sort', 'aggregate', 'aggregate_point', 'aggregate_sort'],
                         hint_values(), ['rows', 'empty', 'missing'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.index_hint_types
            db.rows.insert_many([{'_id': i, 'rank': i} for i in [1, 3, 5]])
            db.create_collection('empty')
            actual = []
            for kind, hint, collection, first in cases:
                if kind.startswith('find'):
                    cmd = {'find': collection, 'hint': hint, 'batchSize': first}
                    if kind == 'find_point': cmd['filter'] = {'_id': 1}
                    if kind == 'find_sort': cmd['sort'] = {'_id': 1}
                else:
                    pipeline = []
                    if kind == 'aggregate_point': pipeline.append({'$match': {'_id': 1}})
                    if kind == 'aggregate_sort': pipeline.append({'$sort': {'_id': 1}})
                    cmd = {'aggregate': collection, 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': first}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def hint_sort_combinations(addresses, client):
    hints = [{}, None, [], '_id_', 'missing', {'_id': 1}, {'_id': -1}, {'$natural': 1},
             {'$natural': -1}, {'$natural': 0}, {'$natural': True}, {'$natural': 1.5},
             {'$natural': Decimal128('1')}, {'$natural': 1, '_id': 1}, {'_id': 1, '$natural': 1}]
    sorts = [None, {}, {'_id': 1}, {'_id': -1}, {'rank': 1}, {'$natural': 1}, {'$natural': -1}]
    cases = list(product(['find', 'aggregate'], hints, sorts, ['rows', 'empty', 'missing'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.index_hint_sorts
            db.rows.insert_many([{'_id': i, 'rank': -i} for i in [1, 3, 5]])
            db.create_collection('empty')
            actual = []
            for kind, hint, sort, collection, first in cases:
                if kind == 'find':
                    cmd = {'find': collection, 'hint': hint, 'batchSize': first}
                    if sort is not None: cmd['sort'] = sort
                else:
                    cmd = {'aggregate': collection, 'pipeline': [] if sort is None else [{'$sort': sort}],
                           'hint': hint, 'cursor': {'batchSize': first}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def hinted_plans(addresses, client):
    hints = [{}, '_id_', {'_id': 1}, {'$natural': 1}, {'$natural': -1}]
    filters = [{}, {'_id': 1}, {'_id': {'$eq': 1}}, {'_id': {'$gte': 1}}, {'rank': {'$lt': 3}}]
    sorts = [None, {'_id': 1}, {'_id': -1}, {'rank': 1}]
    projections = [None, {'_id': 1}, {'_id': 0, 'marker': 1}, {'_id': 0, 'copy': '$_id', 'marker': 1}]
    cases = list(product(['find', 'aggregate'], hints, filters, sorts, projections, [0, 1, 3], [None, 1, 2]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.index_hint_plans
            db.rows.insert_many([{'_id': i, 'rank': -i, 'marker': str(i)} for i in [1, 3, 5]])
            actual = []
            for kind, hint, query, sort, projection, first, limit in cases:
                if kind == 'find':
                    cmd = {'find': 'rows', 'filter': query, 'hint': hint, 'batchSize': first}
                    if sort is not None: cmd['sort'] = sort
                    if projection is not None: cmd['projection'] = projection
                    if limit is not None: cmd['limit'] = limit
                else:
                    pipeline = [{'$match': query}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    if limit is not None: pipeline.append({'$limit': limit})
                    if projection is not None: pipeline.append({'$project': projection})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': first}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def hinted_mutations(addresses, client):
    kinds = ['find', 'find_project', 'aggregate', 'aggregate_include', 'aggregate_project', 'aggregate_residual']
    hints = [{}, '_id_', {'$natural': 1}, {'$natural': -1}]
    cases = list(product(kinds, hints, [None, {'_id': 1}, {'_id': -1}, {'rank': 1}],
                         [1, 31], ['update_cached', 'update_after', 'delete_after', 'append']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.index_hint_mutations
            actual = []
            for kind, hint, sort, first, mutation in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'rank': -i, 'marker': 'old'} for i in range(1, 41)])
                if kind.startswith('find'):
                    cmd = {'find': 'rows', 'hint': hint, 'batchSize': first}
                    if sort is not None: cmd['sort'] = sort
                    if kind == 'find_project': cmd['projection'] = {'_id': 0, 'copy': '$_id', 'marker': 1}
                else:
                    pipeline = [] if sort is None else [{'$sort': sort}]
                    if kind == 'aggregate_include': pipeline.append({'$project': {'_id': 1, 'marker': 1}})
                    if kind == 'aggregate_project': pipeline.append({'$project': {'_id': 0, 'copy': '$_id', 'marker': 1}})
                    if kind == 'aggregate_residual': pipeline.append({'$set': {'copy': '$_id'}})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': first}}
                opened = reply(db, cmd)
                assert opened[0] == 'ok', opened
                _, cursor, rows = opened
                initial = (bool(cursor['id']), [BSON.encode(row) for row in rows])
                reverse = sort in [{'_id': -1}, {'rank': 1}] or sort is None and hint == {'$natural': -1}
                target = (25 if reverse else 16) if mutation.endswith('cached') else (7 if reverse else 34)
                if mutation.startswith('update'): db.rows.update_one({'_id': target}, {'$set': {'marker': 'new'}})
                elif mutation.startswith('delete'): db.rows.delete_one({'_id': target})
                # Keep the appended key last in both stores' physical layouts.
                # Collection scans do not promise a shared identifier order.
                else: db.rows.insert_one({'_id': 41, 'rank': -41, 'marker': 'inserted'})
                following = trace(db, continuation(cursor, 1), 1) if cursor['id'] else []
                actual.append((initial, following))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def indexed_error_order(addresses, client):
    # Deliberately choose identifiers whose BSON equality-key order differs from
    # their ordered-index traversal. Only explicit index plans promise this order.
    branches = {'aa': {'$size': '$bad'}, 'b': {'$arrayElemAt': ['$bad', 0]},
                'z': {'$slice': ['$bad', 1]}}
    expression = {'$switch': {'branches': [
        {'case': {'$eq': ['$_id', key]}, 'then': value} for key, value in branches.items()], 'default': True}}
    cases = list(product(['find', 'aggregate'], ['_id_', {'_id': 1}],
                         [None, {'_id': 1}, {'_id': -1}, {'rank': 1}], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.index_hint_error_order
            db.rows.insert_many([{'_id': key, 'rank': i, 'bad': 'invalid'} for i, key in enumerate(['z', 'aa', 'b'])])
            actual = []
            for kind, hint, sort, first in cases:
                if kind == 'find':
                    cmd = {'find': 'rows', 'filter': {'$expr': expression}, 'hint': hint, 'batchSize': first}
                    if sort is not None: cmd['sort'] = sort
                else:
                    pipeline = [{'$match': {'$expr': expression}}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': first}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def hinted_sort_resources(addresses, client):
    cases = list(product(['find', 'aggregate'], ['_id_', {'_id': 1}, {'$natural': 1}, {'$natural': -1}], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.index_hint_resources
            db.rows.insert_many([{'_id': i, 'payload': 'x'*(6*1024*1024)} for i in range(20)])
            actual = []
            for kind, hint, project in cases:
                if kind == 'find':
                    cmd = {'find': 'rows', 'hint': hint, 'sort': {'_id': 1}, 'batchSize': 0, 'allowDiskUse': False}
                    if project: cmd['projection'] = {'payload': 0}
                else:
                    pipeline = [{'$sort': {'_id': 1}}]
                    if project: pipeline.append({'$project': {'payload': 0}})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint,
                           'cursor': {'batchSize': 0}, 'allowDiskUse': False}
                actual.append(trace(db, cmd))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def index_hint_cases(addresses, client):
    total = 0
    for run in [typed_hints, hint_sort_combinations, hinted_plans, hinted_mutations, indexed_error_order, hinted_sort_resources]:
        count = run(addresses, client)
        print(f'{run.__name__}: {count} reference comparisons passed', flush=True)
        total += count
    return total
