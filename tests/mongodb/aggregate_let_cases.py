"""Command variable binding, field traversal, error order and cursor isolation."""
from itertools import product

from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare, drain
from group_n_cases import traced


def specifications():
    values = [None, True, 1, 'x', [], [1], {}, {'x': 1}, {'x': None}, {'x': '$v'},
              {'x': '$$ROOT'}, {'x': '$$CURRENT'}, {'x': '$$REMOVE'}, {'x': '$$NOW'},
              {'x': '$$CLUSTER_TIME'}, {'x': {'$cond': [True, 1, '$v']}},
              {'x': {'$cond': [False, '$v', 1]}}, {'x': {'$ifNull': [1, '$v']}},
              {'x': {'$size': 1}}, {'x': {'$noSuch': 1}}, {'x': 1, 'y': '$$x'},
              {'y': '$$x', 'x': 1}, {'x': '$$y', 'y': '$$x'},
              {'CURRENT': {'a': 8}, 'x': '$a'}, {'CURRENT': '$$REMOVE', 'x': '$a'},
              {'CURRENT': None, 'x': '$$CURRENT'}, {'x': 1, 'CURRENT': '$$x'},
              {'CURRENT': [], 'x': '$a'}, {'x': {'$cond': [True, 1, {'$size': 1}]}}]
    result = [(value, [{'$project': {'_id': 0, 'x': '$$x'}}]) for value in values]
    names = ['', 'x', 'X', 'x1', 'x_', '_x', '1x', 'x.y', 'x-y', 'é', 'é_1',
             'CURRENT', 'ROOT', 'NOW', 'CLUSTER_TIME', 'REMOVE', 'USER_ROLES',
             'SEARCH_META', 'JS_SCOPE', 'IS_MAP_REDUCE', 'isMapReduce']
    for name, value in product(names, [1, {'a': 2}, '$v', {'$noSuch': 1}]):
        result.append(({name: value}, [{'$project': {'_id': 0, 'x': '$$'+name,
                        'f': '$a', 'r': '$$ROOT.a', 'c': '$$CURRENT.a'}}]))
    for name in ['NOW', 'CLUSTER_TIME', 'USER_ROLES', 'SEARCH_META', 'JS_SCOPE',
                 'IS_MAP_REDUCE', 'REMOVE', 'ROOT', 'CURRENT']:
        for value in ['$$'+name, {'$cond': [True, 1, '$$'+name]},
                      {'$cond': [False, '$$'+name, 1]}, {'$ifNull': [1, '$$'+name]}]:
            result.append(({'x': value}, [{'$project': {'_id': 0, 'x': '$$x'}}]))
    for value, expression in product([{'a': 1}, {'a': [{'b': 2}, {}, {'b': 3}]},
            [{'a': 1}, {'a': 2}], [[{'a': 1}], {'a': [2, 3]}], None, '$$REMOVE'],
            ['$$x', '$$x.a', '$$x.a.b', '$$x.missing', '$$x.0', '$$x.', '$$x..a']):
        result.append(({'x': value}, [{'$project': {'_id': 0, 'v': expression}}]))
    for tag in [b'\x06', b'\x0e']:
        encoded = BSON.encode({'x': None if tag == b'\x06' else 'symbol'})
        original = b'\x0a' if tag == b'\x06' else b'\x02'
        variables = RawBSONDocument(encoded.replace(original+b'x\0', tag+b'x\0'))
        result.append((variables, [{'$project': {'_id': 0, 'v': '$$x', 'type': {'$type': '$$x'}}}]))
    return result


def aggregate_let_parser(addresses, client):
    cases = list(product(specifications(), ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_let_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'a': 3, 'v': 7})
            db.create_collection('empty')
            actual = [traced(db, pipeline, collection, batch, **{'let': variables})
                      for (variables, pipeline), collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def aggregate_let_precedence(addresses, client):
    cases = []
    for variables, pipeline, options in product(
            [1, {'X': 1}, {'x': '$a'}, {'x': {'$size': 1}}],
            [[{'$bad': 1}], [{'$match': 1}], [{'$project': 1}],
             [{'$match': {}, '$limit': 1}], [], [{'$limit': 1}]*1001],
            [{}, {'cursor': 1}, {'cursor': {'batchSize': -1}}, {'allowDiskUse': 1}]):
        cases.append({'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {}, 'let': variables, **options})
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_let_precedence
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'a': 3})
            actual = [drain(db, command) for command in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def aggregate_let_pipeline(addresses, client):
    values = [None, 1, Int64(2**53+1), Decimal128('1.25'), [], {'k': [1, 2]}, '$$REMOVE']
    pipelines = [
        [{'$set': {'bound': '$$x'}}, {'$project': {'_id': 0, 'bound': 1, 'v': 1}}],
        [{'$match': {'$expr': {'$eq': ['$v', '$$x']}}}, {'$project': {'_id': 0, 'v': 1}}],
        [{'$group': {'_id': '$$x', 'first': {'$first': '$$x'}, 'set': {'$addToSet': '$$x'}}}],
        [{'$replaceWith': {'x': '$$x', 'root': '$$ROOT', 'field': '$a'}}],
        [{'$project': {'_id': 0, 'x': '$$x', 'current': '$$CURRENT', 'root': '$$ROOT'}}],
    ]
    cases = list(product(values, pipelines, [False, True], [0, 2, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.aggregate_let_pipeline
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': i, 'v': value}
                                 for i, value in enumerate([None, 1, 2, 3, [], {'k': [1, 2]}])])
            actual = [traced(db, pipeline, batch=batch,
                            **{'let': ({'CURRENT': {'a': 8}} if rebind else {}) | {'x': value}})
                      for value, pipeline, rebind, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def aggregate_let_cursors(addresses, client):
    cases = list(product([0, 1], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.aggregate_let_cursors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(6)])
            actual = []
            for batch, grouped, reverse in cases:
                with client(address, server_api=ServerApi('1', strict=True)) as second:
                    owners = [db, second[db.name]]
                    cursors = []
                    trace = []
                    for i, owner in enumerate(owners):
                        pipeline = ([{'$group': {'_id': '$v', 'v': {'$first': '$$x'}}}]
                                    if grouped else [{'$project': {'v': '$$x'}}])
                        pipeline.append({'$sort': {'_id': 1}})
                        cursor = owner.command({'aggregate': 'rows', 'pipeline': pipeline,
                                                'cursor': {'batchSize': batch}, 'let': {'x': [i, 'bound']}})['cursor']
                        cursors.append(cursor)
                        trace.append((i, bool(cursor['id']), [BSON.encode(r).hex() for r in cursor['firstBatch']]))
                    # An intervening command must neither inherit nor overwrite a cursor's constants.
                    trace.append(traced(db, [{'$project': {'v': '$$x'}}]))
                    trace.append(traced(db, [{'$project': {'v': '$$x'}}], **{'let': {'x': 'other'}}))
                    while any(cursor['id'] for cursor in cursors):
                        for i in ([1, 0] if reverse else [0, 1]):
                            if not cursors[i]['id']: continue
                            cursor = owners[i].command({'getMore': cursors[i]['id'], 'collection': 'rows',
                                                        'batchSize': 1})['cursor']
                            cursors[i] = cursor
                            trace.append((i, bool(cursor['id']), [BSON.encode(r).hex() for r in cursor['nextBatch']]))
                    actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
