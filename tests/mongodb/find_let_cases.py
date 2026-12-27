"""Find command constants, validation order and cursor-owned bindings."""
from itertools import product

from bson import BSON, Decimal128, Int64
from pymongo.server_api import ServerApi

from aggregate_cases import compare, reply
from aggregate_let_cases import specifications


def traced_find(db, command):
    result = reply(db, command)
    trace = []
    while result[0] != 'error':
        _, cursor, rows = result
        trace.append((bool(cursor['id']), [BSON.encode(row).hex() for row in rows]))
        if not cursor['id']:
            return trace
        result = reply(db, {'getMore': cursor['id'], 'collection': command['find'], 'batchSize': 2})
    trace.append(result)
    return trace


def find_let_parser(addresses, client):
    cases = list(product(specifications(), ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.find_let_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'a': 3, 'v': 7})
            db.create_collection('empty')
            actual = [traced_find(db, {'find': collection, 'projection': pipeline[0]['$project'],
                                      'let': variables, 'batchSize': batch})
                      for (variables, pipeline), collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def find_let_precedence(addresses, client):
    cases = [({'find': collection, 'let': variables, **options})
             for variables, options, collection in product(
                 [None, 1, [], {}, {'x': 1}, {'X': 1}, {'x': '$a'}, {'x': {'$size': 1}}],
                 [{}, {'filter': 1}, {'projection': 1}, {'sort': 1}, {'sort': {'a': 0}},
                  {'hint': 1}, {'batchSize': -1}, {'filter': {'$bad': 1}},
                  {'projection': {'a': {'$bad': 1}}}, {'filter': {'$expr': {'$size': 1}}},
                  {'projection': {'r': '$$missing'}}, {'skip': -1}, {'singleBatch': 1},
                  {'allowDiskUse': 1}], ['rows', 'missing'])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.find_let_precedence
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'a': 3})
            actual = [traced_find(db, command) for command in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def find_let_queries(addresses, client):
    cases = list(product([None, 1, Int64(2**53+1), Decimal128('1.25'), [], {'k': [1, 2]}, '$$REMOVE'],
                         [False, True], [False, True], [0, 1, 101], ['natural', 'identifier', 'hint']))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.find_let_queries
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': i, 'v': value} for i, value in enumerate(
                [None, 1, Int64(2**53+1), Decimal128('1.25'), [], {'k': [1, 2]}])])
            actual = []
            for value, rebind, filtered, batch, access in cases:
                variables = ({'CURRENT': {'a': 8}} if rebind else {}) | {'x': value}
                query = {'$expr': {'$eq': ['$v', '$$x']}} if filtered else {}
                options = {'sort': {'_id': 1}} if access == 'identifier' else {'hint': '_id_'} if access == 'hint' else {}
                actual.append(traced_find(db, {'find': 'rows', 'filter': query, 'let': variables,
                    'projection': {'_id': 0, 'x': '$$x', 'a': '$a', 'r': '$$ROOT.a', 'c': '$$CURRENT.a'},
                    'batchSize': batch, **options}))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def find_let_cursors(addresses, client):
    cases = list(product([0, 1], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.find_let_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i} for i in range(6)])
            actual = []
            for batch, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]
                    cursors = []
                    trace = []
                    for i, owner in enumerate(owners):
                        cursor = owner.command({'find': 'rows', 'sort': {'_id': 1},
                            'projection': {'x': '$$x'}, 'let': {'x': [i, 'bound']}, 'batchSize': batch})['cursor']
                        cursors.append(cursor)
                        trace.append((i, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['firstBatch']]))
                    trace.append(traced_find(db, {'find': 'rows', 'projection': {'x': '$$x'}}))
                    trace.append(traced_find(db, {'find': 'rows', 'projection': {'x': '$$x'}, 'let': {'x': 'other'}}))
                    while any(cursor['id'] for cursor in cursors):
                        for i in ([1, 0] if reverse else [0, 1]):
                            if not cursors[i]['id']: continue
                            cursor = owners[i].command({'getMore': cursors[i]['id'], 'collection': 'rows',
                                                        'batchSize': 1})['cursor']
                            cursors[i] = cursor
                            trace.append((i, bool(cursor['id']), [BSON.encode(row).hex() for row in cursor['nextBatch']]))
                    actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
