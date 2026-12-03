"""Automatic sorted index selection, streaming evaluation and catalog lifetimes."""
from itertools import product

from aggregate_cases import compare
from find_error_cases import trace

PATTERNS = [[('k', 1)], [('k', -1)], [('k', 1), ('n', -1)], [('n', 1), ('k', 1)]]
QUERIES = [{}, {'m': 1}, {'$expr': {'$gt': ['$m', 0]}}, {'n': 1}]


def opening(kind, query, sort, projection, batch, skip=0, limit=0, hint=None):
    if kind == 'find':
        result = {'find': 'rows', 'filter': query, 'sort': sort, 'projection': projection,
                  'batchSize': batch, 'skip': skip, 'limit': limit}
    else:
        pipeline = [{'$match': query}, {'$sort': sort}]
        if skip: pipeline.append({'$skip': skip})
        if limit: pipeline.append({'$limit': limit})
        pipeline.append({'$project': projection})
        result = {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}}
    if hint is not None: result['hint'] = hint
    return result


def seed(db, multikey, pattern, state='ready', count=12):
    db.rows.insert_many([{'_id': i, 'k': [i, i + 100] if multikey else i,
                         'n': i % 2, 'm': 1, 'v': i} for i in reversed(range(1, count + 1))])
    options = {state: True} if state in ['hidden', 'sparse'] else {}
    db.rows.create_index(PATTERNS[pattern], name='candidate', **options)


def automatic_sort_single(addresses, client):
    cases = list(product(['find', 'aggregate'], range(4), [False, True], range(4),
                         [1, -1], [0, 1, 101], [(0, 0), (2, 3)]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, pattern, multikey in product(['find', 'aggregate'], range(4), [False, True]):
                db = connection.automatic_sort_single; connection.drop_database(db.name)
                seed(db, multikey, pattern)
                for case in [case for case in cases if case[:3] == (kind, pattern, multikey)]:
                    _, _, _, query, direction, batch, (skip, limit) = case
                    actual.append(trace(db, opening(kind, QUERIES[query], {'k': direction},
                                        {'_id': 1, 'v': 1}, batch, skip, limit)))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sort_errors(addresses, client):
    cases = list(product(['find', 'aggregate'], [0, 2], [False, True], [1, -1],
                         ['query', 'projection'], [0, 1, 101], [1, 7, 12]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, pattern, multikey, direction, mode, batch, bad in cases:
                db = connection.automatic_sort_errors; connection.drop_database(db.name)
                seed(db, multikey, pattern)
                db.rows.update_one({'_id': bad}, {'$set': {'v': 0}})
                expression = {'$divide': [1, '$v']}
                query = {'$expr': {'$gt': [expression, 0]}} if mode == 'query' else {}
                projection = {'_id': 1, **({'r': expression} if mode == 'projection' else {})}
                actual.append(trace(db, opening(kind, query, {'k': direction}, projection, batch)))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def sort_lifetimes(addresses, client, hiding):
    operations = ['move', 'array', 'reinsert', 'update', 'drop_used', 'drop_other', 'recreate']
    if hiding: operations = ['hide']
    cases = list(product(['find', 'aggregate'], [False, True], [1, -1], [0, 1], operations))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, multikey, direction, batch, operation in cases:
                db = connection.automatic_sort_lifetimes; connection.drop_database(db.name)
                seed(db, multikey, 0, count=6)
                db.rows.create_index('m', name='other')
                def mutate():
                    if operation == 'move': db.rows.update_one({'_id': 1}, {'$set': {'k': 20}})
                    elif operation == 'array': db.rows.update_one({'_id': 1}, {'$set': {'k': [20, 21]}})
                    elif operation == 'reinsert':
                        db.rows.delete_one({'_id': 1}); db.rows.insert_one({'_id': 1, 'k': 20, 'v': 99})
                    elif operation == 'update': db.rows.update_many({}, {'$set': {'v': 99}})
                    elif operation == 'hide': db.command({'collMod': 'rows', 'index': {'name': 'candidate', 'hidden': True}})
                    else:
                        db.rows.drop_index('other' if operation == 'drop_other' else 'candidate')
                        if operation == 'recreate': db.rows.create_index('k', name='candidate')
                # QueryPlanKilled wording contains server-generated index identifiers;
                # preserve its code and cleanup behavior separately from expression text.
                rows = trace(db, opening(kind, {}, {'k': direction}, {'_id': 1, 'v': 1}, batch), mutate)
                for row in rows:
                    if row.get('code') == 175:
                        code = row['code']; name = row['codeName']; row.clear(); row.update(code=code, codeName=name)
                actual.append(rows); connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sort_lifetimes(addresses, client):
    return sort_lifetimes(addresses, client, False)


def automatic_sort_hide_pending(addresses, client):
    return sort_lifetimes(addresses, client, True)


def sort_catalog(addresses, client, exact_errors):
    cases = list(product(['find', 'aggregate'], ['ready', 'hidden', 'sparse'],
                         [None, {'$natural': 1}, '_id_', 'candidate'], [0, 1, 101]))
    if exact_errors: cases = [case for case in cases if case[1:3] == ('hidden', 'candidate')]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, state, hint, batch in cases:
                db = connection.automatic_sort_catalog; connection.drop_database(db.name)
                seed(db, False, 0, state, count=6)
                db.rows.insert_one({'_id': 0, 'v': 1})
                # A later mutation distinguishes a blocking sort from a streaming scan.
                rows = trace(db, opening(kind, {}, {'k': 1}, {'_id': 1, 'v': 1}, batch, hint=hint),
                             lambda: db.rows.update_many({}, {'$set': {'v': 99}}))
                if not exact_errors:
                    for row in rows:
                        if row.get('code') == 2:
                            # Detailed invalid-hint diagnostics have a separate pending check.
                            code = row['code']; name = row['codeName']; row.clear(); row.update(code=code, codeName=name)
                actual.append(rows)
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sort_bounds(addresses, client):
    shapes = [
        (0, False, {'k': {'$gte': 3, '$lte': 10}}, 'k'),
        (0, False, {'k': {'$in': [2, 4, 7]}}, 'k'),
        (3, False, {'n': 1}, 'k'),
        (3, False, {'n': {'$in': [0, 1]}}, 'k'),
        (2, False, {'k': 5}, 'n'),
        (2, True, {'n': 1}, 'k'),
        (3, True, {'n': 1}, 'k'),
    ]
    cases = list(product(['find', 'aggregate'], range(len(shapes)), [1, -1],
                         [0, 1, 101], [(0, 0), (1, 3)]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, shape, direction, batch, (skip, limit) in cases:
                pattern, multikey, query, field = shapes[shape]
                db = connection.automatic_sort_bounds; connection.drop_database(db.name)
                seed(db, multikey, pattern)
                actual.append(trace(db, opening(kind, query, {field: direction}, {'_id': 1, 'v': 1}, batch, skip, limit),
                                    lambda: db.rows.update_many({}, {'$set': {'v': 99}})))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sort_catalog(addresses, client):
    return sort_catalog(addresses, client, False)


def automatic_sort_hint_errors_pending(addresses, client):
    return sort_catalog(addresses, client, True)
