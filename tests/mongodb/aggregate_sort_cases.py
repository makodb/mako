"""Blocking sorts, shared keys, top-k rewrites and source cursor lifetime."""
from hashlib import sha256
from itertools import product
from bson import BSON, Binary, Decimal128, Int64, Regex
from aggregate_cases import compare, reply
from aggregate_source_cases import cursor_trace
from aggregate_transform_cases import run_cases


def aggregate_sort_cases(addresses, client):
    return (sort_parser(addresses, client) + sort_values(addresses, client)
            + sort_composition(addresses, client) + sort_lifecycle(addresses, client)
            + sort_resources(addresses, client) + sort_array_identifiers(addresses, client))


def sort_array_identifiers(addresses, client):
    pairs = [([0, 2, 4], [2, 0, -2]), ([], [-1]), ([None], [1]),
             ([[4, -2]], [[1, 0]]), ([{'a': 2}, {'a': 0}], [{'a': 1}, {'a': -1}]),
             ([0, 'x'], [-1, 'z'])]
    cases = []
    for pair, source, direction, pattern, batch, top in product(
            pairs, ['group', 'classic_group', 'project', 'replace'], [1, -1],
            ['identifier', 'compound', 'metadata_first', 'metadata_last', 'nested'], [0, 1, 101], [False, True]):
        rows = [{'_id': i, 'v': value} for i, value in enumerate(pair)]
        key = {'k': '$v'} if pattern == 'nested' else '$v'
        if source.endswith('group'):
            prefix = ([{'$set': {'unused': 1}}] if source == 'classic_group' else [])
            prefix += [{'$group': {'_id': key, 'r': {'$first': '$_id'}}}]
        elif source == 'project':
            prefix = [{'$project': {'_id': key, 'r': '$_id'}}]
        else:
            prefix = [{'$replaceWith': {'_id': key, 'r': '$_id'}}]
        spec = {'_id.k' if pattern == 'nested' else '_id': direction}
        if pattern == 'compound': spec['r'] = 1
        if pattern == 'metadata_first': spec = {'m': {'$meta': 'randVal'}, **spec}
        if pattern == 'metadata_last': spec['m'] = {'$meta': 'randVal'}
        pipeline = prefix + [{'$sort': spec}] + ([{'$limit': 1}] if top else [])
        cases.append((rows, pipeline, batch))
    return run_cases(addresses, client, 'aggregate_sort_array_identifiers', cases, more=1)


def sort_parser(addresses, client):
    specs = [None, True, False, 1, '', [], {}, {'$natural': 1}, {'$natural': -1}]
    directions = [None, True, False, '1', [], {}, 0, 1, -1, 1.9, -1.9, 0.9, 2,
                  float('nan'), float('inf'), Int64(2**63-1), Decimal128('1.1'),
                  Decimal128('1.5'), Decimal128('-1.5'), Decimal128('NaN')]
    specs += [{'a': value} for value in directions]
    specs += [{'a': {'$meta': name}} for name in ['textScore', 'randVal', 'geoNearDistance', 'searchScore',
               'vectorSearchScore', 'score', 'sortKey', 'recordId', 'bad', None, 1]]
    specs += [{'a': {'$meta': 'textScore', 'extra': 1}}, {'a': {'$expr': 1}}]
    specs += [{name: 1} for name in ['', 'a.', 'a..b', 'a.$x', '$id', 'a.$searchSortValues']]
    specs += [{'.'.join(['a']*count): 1} for count in [128, 129, 199, 200, 201]]
    specs += [{f'a{i}': 1 for i in range(count)} for count in [32, 33, 100]]
    cases = [(rows, prefix + [{'$sort': spec}], batch)
             for rows, spec, prefix, batch in product([[], [{'_id': 1, 'a': [2, 1]}]], specs,
                 [[], [{'$unwind': '$a'}]], [0, 10])]
    for spec in [{f'a{i}': 1 for i in range(33)}, {'a': {'$meta': 'textScore'}}, {'a': {'$meta': 'randVal'}}]:
        for tail in [[{'$sort': {'_id': 1}}], [{'$project': {'r': {'$size': 1}}}], [{'$unknown': 1}], [{'$limit': -1}]]:
            cases.append(([], [{'$sort': spec}] + tail, 0))
    cases += [([], [{'$sort': {'a': 1}}]*count, 0) for count in [1000, 1001]]
    cases += [([], [{'$sort': {'a': {'$meta': 'textScore'}}}, {'$sort': {'a': 1}}, {'$project': {'r': {'$size': 1}}}], 0),
              ([], [{'$sort': {'a': {'$meta': 'textScore'}}}, {'$limit': 1}, {'$sort': {'a': 1}}], 0)]
    return run_cases(addresses, client, 'aggregate_sort_parser', cases, more=1)


def sort_values(addresses, client):
    values = [None, False, True, -2, Int64(1), 2.5, Decimal128('2.50'), '', 'x', Binary(b'x'),
              Regex('x'), [], [3, 1], [[1, 2]], {'b': 2}, [{'b': 1}, {'b': 3}],
              {'b': [2, 1]}, [{'0': 1}, 2]]
    rows = [{'_id': i, 'a': value} for i, value in enumerate(values)] + [{'_id': len(values)}]
    cases = [(rows, prefix + [{'$sort': {path: direction, '_id': 1}}], batch)
             for prefix, path, direction, batch in product([[], [{'$set': {'a': '$a'}}]],
                 ['a', 'a.b', 'a.0', 'a.0.b'], [1, -1], [0, 1, 10])]
    for value, spec in product([[1, 2], [], {'b': [1, 2]}, [{'b': 1}, {'b': 2}], [{'b': [1, 2]}]],
                              [{'a': 1, 'b': 1}, {'a.b': 1, 'b.b': 1}, {'a': 1, 'a.b': 1}]):
        cases.append(([{'_id': 1, 'x': value}], [{'$set': {'a': '$x', 'b': '$x'}}, {'$sort': spec}], 0))
    return run_cases(addresses, client, 'aggregate_sort_values', cases, more=1)


def sort_composition(addresses, client):
    rows = [{'_id': i, 'a': [3, 1, 2], 'b': 5-i} for i in range(5)]
    heads = [[{'$sort': {'b': 1}}], [{'$unwind': '$a'}, {'$sort': {'a': 1, '_id': 1}}],
             [{'$sort': {'b': 1}}, {'$unwind': '$a'}],
             [{'$count': 'n'}, {'$set': {'a': [3, 1, 2]}}, {'$unwind': '$a'}, {'$sort': {'a': 1}}],
             [{'$sort': {'b': 1}}, {'$count': 'n'}, {'$set': {'a': [3, 1, 2]}}, {'$unwind': '$a'}, {'$sort': {'a': 1}}],
             [{'$set': {'x': '$b'}}, {'$sort': {'x': -1}}]]
    tails = [[], [{'$limit': 1}], [{'$skip': 1}, {'$limit': 2}], [{'$count': 'n'}],
             [{'$project': {'_id': 1}}], [{'$sort': {'_id': 1}}, {'$limit': 2}],
             [{'$limit': 2}, {'$sort': {'_id': 1}}], [{'$match': {'_id': 99}}],
             [{'$limit': 3}, {'$skip': 1}, {'$limit': 1}]]
    cases = [(rows, head + tail, batch) for head, tail, batch in product(heads, tails, [0, 1, 3, 30])]
    for value in [1, [1, 2]]:
        for head, tail in product([[{'$set': {'r': {'$size': '$a'}}}, {'$sort': {'_id': 1}}],
                                   [{'$sort': {'a': 1, 'b': 1}}],
                                   [{'$sort': {'a': 1, 'b': 1}}, {'$sort': {'_id': 1}}]],
                                  [[{'$match': {'_id': 99}}], [{'$match': {'$expr': False}}],
                                   [{'$limit': 1}], [{'$count': 'n'}]]):
            cases.append(([{'_id': 1, 'a': value, 'b': [2, 3]}], head + tail, 0))
    for value, stage, tail in product([None, 1, [], [1, 2], [{'x': 1}, 2], {'b': [1, 2]}],
                                     [{'$set': {'a.b': 3}}, {'$set': {'a': {'b': 3}}}, {'$project': {'a.b': {'$literal': 3}}}],
                                     [[{'$project': {'a.b': 1}}], [{'$sort': {'a.b': 1}}, {'$project': {'a.b': 1}}],
                                      [{'$unwind': '$a'}, {'$count': 'n'}], [{'$replaceWith': {'r': '$a.b'}}]]):
        cases.append(([{'_id': 1, 'a': value}], [stage] + tail, 1))
    for query, spec, prefix, batch in product([{'_id': 1}, {'_id': {'$eq': 1}}, {'_id': 99}],
                                             [{'a': 1, 'b': 1}, {'a.0': 1}, {'_id': -1}],
                                             [[], [{'$skip': 1}]], [0, 1, 10]):
        cases.append(([{'_id': 1, 'a': [1, {'0': 2}], 'b': [3, 4]}], [{'$match': query}] + prefix + [{'$sort': spec}], batch))
    for spec, prefix in product([{'m': {'$meta': 'randVal'}, '_id': 1}, {'_id': 1, 'm': {'$meta': 'randVal'}}],
                               [[], [{'$unwind': '$a'}], [{'$set': {'x': 1}}]]):
        cases.append(([{'_id': i, 'a': [i]} for i in reversed(range(20))], prefix + [{'$sort': spec}], 1))
    return run_cases(addresses, client, 'aggregate_sort_composition', cases, more=1)


def sort_lifecycle(addresses, client):
    pipelines = [[{'$sort': {'_id': -1}}], [{'$sort': {'a': 1, '_id': 1}}],
                 [{'$sort': {'a': 1, '_id': 1}}, {'$limit': 2}],
                 [{'$sort': {'a': 1, '_id': 1}}, {'$skip': 1}, {'$limit': 2}],
                 [{'$unwind': '$a'}, {'$sort': {'a': 1, '_id': 1}}],
                 [{'$sort': {'_id': -1}}, {'$unwind': '$a'}],
                 [{'$unwind': '$a'}, {'$sort': {'_id': -1}}, {'$limit': 2}],
                 [{'$count': 'n'}, {'$set': {'a': [3, 1, 2]}}, {'$unwind': '$a'}, {'$sort': {'a': 1}}],
                 [{'$sort': {'_id': -1}}, {'$count': 'n'}, {'$set': {'a': [3, 1, 2]}}, {'$unwind': '$a'}, {'$sort': {'a': 1}}]]
    cases = list(product(pipelines, [3, 35], [0, 1, 3], ['drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_sort_lifecycle
            actual = []
            for pipeline, count, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [3, 1, 2]} for i in range(count)])
                actual.append(cursor_trace(db, pipeline, batch, change))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def disk_trace(db, pipeline, disk, batch=1):
    result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'allowDiskUse': disk, 'cursor': {'batchSize': batch}})
    trace = []
    while result[0] != 'error':
        _, cursor, rows = result
        trace.append((bool(cursor['id']), [sha256(BSON.encode(row)).digest() for row in rows]))
        if not cursor['id']: break
        result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
    if result[0] == 'error': trace.append(result)
    return trace


def sort_resources(addresses, client):
    small = []
    for sort, projection in product([{'a': 1}, {'a.0': 1}, {'a.b': 1}, {'rank': 1}],
                                    [{'a': ['$payload']*3}, {'a': {'b': ['$payload']*3}}]):
        small.append([{'$set': projection}, {'$sort': sort}, {'$project': {'_id': 1}}])
    large = [[{'$sort': {'rank': 1}}],
             [{'$sort': {'rank': 1}}, {'$project': {'_id': 1}}],
             [{'$sort': {'rank': 1}}, {'$count': 'n'}],
             [{'$sort': {'rank': 1}}, {'$limit': 1}],
             [{'$sort': {'rank': 1}}, {'$skip': 2}, {'$limit': 1}],
             [{'$set': {'copy': '$payload'}}, {'$sort': {'rank': 1}}, {'$project': {'_id': 1}}],
             [{'$set': {'copy': '$payload'}}, {'$sort': {'rank': 1}}, {'$limit': 1}, {'$project': {'_id': 1}}],
             [{'$unwind': '$a'}, {'$sort': {'a': 1, '_id': 1}}, {'$project': {'_id': 1}}],
             [{'$unwind': '$a'}, {'$sort': {'a': 1, '_id': 1}}, {'$count': 'n'}]]
    cases = [(count, pipeline, disk) for count, pipelines in [(1, small), (14, large)]
             for pipeline, disk in product(pipelines, [False, True])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.aggregate_sort_resources
            actual = []
            current = None
            for count, pipeline, disk in cases:
                if current != count:
                    db.rows.drop()
                    db.rows.insert_many([{'_id': i, 'rank': count-i, 'a': [3, 1, 2], 'payload': 'x'*(9*1024*1024)} for i in range(count)])
                    current = count
                actual.append(disk_trace(db, pipeline, disk))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)
