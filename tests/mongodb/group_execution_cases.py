"""Execution-path decisions made while parsing and optimizing group expressions."""
from itertools import product

from bson import BSON, Int64
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from group_cases import grouped


def execution_expressions():
    arrays = [{'$size': '$a'}, {'$arrayElemAt': ['$a', 0]}, {'$first': '$a'},
              {'$last': '$a'}, {'$slice': ['$a', 1]}, {'$in': [1, '$a']}, {'$type': '$a'}]
    constant_arrays = [{'$size': {'$literal': []}}, {'$arrayElemAt': [{'$literal': [1]}, 0]},
                       {'$first': {'$literal': [1]}}, {'$last': {'$literal': [1]}},
                       {'$slice': [{'$literal': [1]}, 1]}, {'$in': [1, {'$literal': [1]}]},
                       {'$type': {'$literal': 1}}]
    expressions = [None, '$x', '$a.0', '$a.00', '$x.0', '$a.-1', '$$ROOT',
                   {'x': '$x'}, ['$x'], {'$literal': {'$size': '$a'}},
                   {'$isNumber': '$x'}, {'$isArray': '$a'}, {'$ifNull': ['$x', 1]},
                   {'$cond': [True, '$x', 0]}, {'$eq': ['$x', 1]}, {'$cmp': ['$x', 1]},
                   {'$not': ['$x']}, {'$switch': {'branches': [{'case': True, 'then': '$x'}], 'default': 0}}]
    expressions += arrays + constant_arrays
    for operator in ['$and', '$or']:
        expressions += [{operator: v} for v in [[], [True], [False], ['$x'], ['$x', True],
                       ['$x', False], ['$x', '$x'], [{'$eq': ['$x', 1]}, True],
                       [{'$eq': ['$x', 1]}, False], [{'$eq': ['$x', 1]}, {'$eq': ['$x', 1]}]]]
    for expression in arrays + [{'$and': ['$x', True]}, {'$or': ['$x', False]}]:
        expressions += [
            {'$cond': [True, 1, expression]},
            {'$ifNull': [1, expression]},
            {'$switch': {'branches': [{'case': False, 'then': expression}], 'default': 1}},
            {'x': expression},
        ]
    return expressions


def execution_pipeline(expression, position, series):
    prefix = [{'$match': {'series': series}}]
    group = {'_id': None, 'n': {'$stdDevPop': '$v'}, 'avg': {'$avg': '$v'},
             'min': {'$min': '$v'}, 'max': {'$max': '$v'}}
    if position == 'key': group['_id'] = expression
    elif position == 'accumulator': group['extra'] = {'$first': expression}
    if position == 'match-before':
        prefix.append({'$match': {'$expr': {'$eq': [expression, expression]}}})
    if position == 'before-skip': prefix.append({'$skip': 1})
    if position == 'before-limit': prefix.append({'$limit': 3})
    if position not in ['before-no-sort', 'before-skip', 'before-limit', 'before-filter']: prefix.append({'$sort': {'_id': 1}})
    if position in ['before', 'before-no-sort', 'before-skip', 'before-limit', 'before-filter']:
        prefix.append({'$project': {'v': 1, 'a': 1, 'x': 1, 'extra': expression}})
        if position == 'before-filter':
            prefix.append({'$match': {'$expr': {'$eq': ['$extra', '$extra']}}})
    if position == 'two-groups':
        prefix += [{'$group': {'_id': '$_id', 'v': {'$first': '$v'}, 'a': {'$first': '$a'},
                               'x': {'$first': '$x'}, 'count': {'$count': {}}, 'extra': {'$first': expression}}},
                   {'$sort': {'_id': 1}}]
    pipeline = prefix + [{'$group': group}]
    if position == 'after': pipeline.append({'$project': {'n': 1, 'extra': expression}})
    if position == 'match-after': pipeline.append({'$match': {'$expr': {'$eq': [expression, expression]}}})
    return pipeline


def group_execution_expressions(addresses, client):
    cases = list(product(execution_expressions(),
                        ['key', 'accumulator', 'before', 'before-no-sort', 'before-skip', 'before-limit', 'before-filter', 'after',
                         'match-before', 'match-after', 'two-groups'], range(3), [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_execution_expressions
            connection.drop_database(db.name)
            values = [[float('nan'), -float('nan'), 0], [1, Int64(1), 1.0],
                      [Int64(2**63-1), 1, Int64(-(2**63-1))]]
            db.rows.insert_many([{'_id': series * 3 + i, 'series': series, 'v': value,
                                  'a': [1, 2], 'x': 1}
                                 for series, row in enumerate(values) for i, value in enumerate(row)])
            results = [grouped(db, execution_pipeline(expression, position, series), batch=batch)
                       for expression, position, series, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_execution_cursors(addresses, client):
    expressions = [1, '$x', {'$size': '$a'}, {'$and': ['$x', True]}, {'$and': ['$x', '$x']},
                   {'$ifNull': [1, {'$size': '$a'}]}]
    cases = list(product(expressions, ['plain', 'trial'], [0, 1],
                         ['update', 'dropindex', 'delete', 'dropcollection']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_execution_cursors
            connection.drop_database(db.name)
            results = []
            for expression, mode, first, action in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'k': i % 3, 'v': 1, 'x': 1} for i in range(240)])
                db.rows.create_index([('a', 1), ('b', -1)], name='candidate')
                pipeline = [] if mode == 'plain' else [{'$match': {'a': {'$lt': 2, '$gt': 8}}}]
                pipeline += [{'$group': {'_id': '$k', 'n': {'$stdDevPop': '$v'},
                                         'sum': {'$sum': '$v'}, 'extra': {'$first': expression}}},
                             {'$sort': {'_id': 1}}]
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


def group_execution_boundaries(addresses, client):
    # A failing second accumulator identifies its executor without depending on
    # unspecified first-group output order. Count prevents a distinct-index rewrite.
    cases = list(product(execution_expressions(), [[], [{'$sort': {'_id': 1}}],
                         [{'$skip': 1}], [{'$limit': 2}], [{'$match': {'count': {'$gt': 0}}}],
                         [{'$project': {'_id': 1, 'count': 1}}], [{'$project': {'extra': 0}}]], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_execution_boundaries
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': [1, 2], 'x': 1} for i in range(3)])
            results = []
            for expression, between, batch in cases:
                pipeline = [{'$group': {'_id': '$_id', 'count': {'$count': {}},
                                         'extra': {'$first': expression}}}] + between + [
                            {'$group': {'_id': None, 'error': {'$mergeObjects': 1}}}]
                results.append(grouped(db, pipeline, batch=batch))
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
