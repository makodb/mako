"""Stable API index visibility and catalog effects.

Hint failures compare code/name; exact planner diagnostic formatting remains
covered by the separate pending automatic-sort hint diagnostic cases.
"""
from itertools import product
from pymongo.errors import OperationFailure
from pymongo.server_api import ServerApi
from aggregate_cases import compare
from automatic_sort_cases import opening
from find_error_cases import trace
from create_index_cases import observe


def setup(db, catalog):
    db.client.drop_database(db.name)
    if catalog == 'missing':
        return
    db.create_collection('rows')
    if catalog != 'empty':
        db.rows.insert_many([{'_id': 0, 'v': 0}, {'_id': 1, 'k': None, 'v': 1},
                             {'_id': 2, 'k': 2, 'v': 2}, {'_id': 3, 'k': 3, 'v': 3}])
    if catalog != 'ordinary':
        db.rows.create_index('k', name='candidate', sparse=True)
    if catalog in ['ordinary', 'both']:
        db.rows.create_index('k', name='ordinary')


def automatic_sparse_api_reads(addresses, client):
    cases = list(product([None, False, True], ['sparse', 'ordinary', 'both', 'empty', 'missing'],
                         ['find', 'aggregate'], [None, 'candidate', {'k': 1}, 'ordinary'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as ordinary:
            actual = []
            for strict, catalog, kind, hint, batch in cases:
                with client(address, server_api=ServerApi('1', strict=strict)) as reader:
                    db = ordinary.automatic_sparse_api_reads
                    setup(db, catalog)
                    # Only the ordinary duplicate qualifies for null equality.
                    # General competing ordinary/sparse trials are tracked separately.
                    query = {'k': None} if catalog == 'both' else {'k': {'$exists': True}}
                    command = opening(kind, query, {'k': 1}, {'_id': 1, 'v': 1}, batch, hint=hint)
                    result = trace(reader[db.name], command, lambda: db.rows.update_many({}, {'$set': {'v': 99}}))
                    actual.append([{key: value for key, value in part.items() if key in ['rows', 'open', 'code', 'codeName', 'cursor_after_error']}
                                   for part in result])
                    ordinary.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sparse_api_counts(addresses, client):
    cases = list(product([None, False, True], ['sparse', 'ordinary', 'both', 'empty', 'missing'],
                         [None, 'candidate', {'k': 1}, 'ordinary'], [{'k': None}, {'k': {'$exists': True}}]))
    expected = None
    for address in reversed(addresses):
        with client(address) as ordinary:
            actual = []
            for strict, catalog, hint, query in cases:
                with client(address, server_api=ServerApi('1', strict=strict)) as reader:
                    db = ordinary.automatic_sparse_api_counts
                    setup(db, catalog)
                    command = {'count': 'rows', 'query': query}
                    if hint is not None:
                        command['hint'] = hint
                    try:
                        reply = reader[db.name].command(command)
                    except OperationFailure as error:
                        reply = {'code': error.code, 'codeName': error.details.get('codeName')}
                    actual.append(reply)
                    ordinary.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sparse_api_create(addresses, client):
    options = [{field: value} for field in ['sparse', 'background'] for value in [None, False, True, 'true']]
    cases = list(product([False, True], [False, True], [False, True], options))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for existing, strict, deprecated, option in cases:
                db = connection.automatic_sparse_api_create
                connection.drop_database(db.name)
                if existing:
                    db.rows.insert_many([{'_id': 0}, {'_id': 1, 'k': None}, {'_id': 2, 'k': 2}])
                command = {'createIndexes': 'rows', 'indexes': [{'key': {'k': 1}, 'name': 'candidate', **option}],
                           'apiVersion': '1', 'apiStrict': strict, 'apiDeprecationErrors': deprecated}
                result, indexes, names = observe(db, command)
                actual.append((result, [value.hex() for value in indexes], names))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)
