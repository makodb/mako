"""Aggregate transforms, shared match inputs, stage movement and cursor errors."""
from itertools import product

from bson import BSON, Decimal128, Int64, Regex
from aggregate_cases import compare, reply


def execute(db, pipeline, batch=10, collection='rows', more=2):
    result = reply(db, {'aggregate': collection, 'pipeline': pipeline, 'cursor': {'batchSize': batch}})
    trace = []
    while result[0] != 'error':
        _, cursor, rows = result
        trace.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
        if not cursor['id']:
            break
        result = reply(db, {'getMore': cursor['id'], 'collection': collection, 'batchSize': more})
    if result[0] == 'error':
        trace.append(result)
    return trace


def run_cases(addresses, client, name, cases, more=2):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection[name]
            actual = []
            for rows, pipeline, batch in cases:
                db.rows.delete_many({})
                if rows:
                    db.rows.insert_many(rows)
                actual.append(execute(db, pipeline, batch, more=more))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def aggregate_transform_cases(addresses, client):
    sources = [[], [{'_id': 1}], [{'_id': 1, 'a': [1, Int64(2), None], 'b': {'x': 3}}],
               [{'_id': 1, 'a': [{'x': 1}, 2, [{'x': 3}]], 'b': 7}],
               [{'_id': 1, 'a': {'x': 1, 'y': 2}, 'b': [2, 3]}]]
    values = [None, 1, 0, True, {}, {'x': 1}, {'x': '$b'}, ['$a', '$missing'],
              '$a', '$a.x', '$$ROOT', '$$REMOVE', {'$literal': {'x': 1}},
              {'$slice': ['$a', 1]}, {'$type': '$a'}, {'$ifNull': ['$a', '$b']}]
    stages = [{stage: {path: value}} for stage, path, value in product(
        ['$set', '$addFields', '$project'], ['a', 'a.x', '_id', 'r'], values)]
    stages += [{'$unset': value} for value in ['a', ['a', 'b'], '_id', 'a.x', ['a', 'a.x']]]
    stages += [{'$replaceWith': value} for value in [{}, '$a', '$$ROOT', None, 1, {'r': '$a'}, {'$literal': {'$bad': 1}}]]
    stages += [{'$replaceRoot': {'newRoot': value}} for value in [{}, '$a', {'r': '$a'}]]
    cases = [(rows, [stage], 10) for rows, stage in product(sources, stages)]
    cases += [([{'_id': 1}], [{'$match': {'_id': 1}}] * 1000, 10),
              ([{'_id': 1}], [{'$match': {'$expr': True}}] * 1000, 10)]
    count = run_cases(addresses, client, 'aggregate_transform', cases)
    return (count + aggregate_movement(addresses, client) + aggregate_transform_errors(addresses, client)
            + aggregate_transform_cursors(addresses, client) + aggregate_filters(addresses, client)
            + aggregate_shared(addresses, client) + aggregate_source_batches(addresses, client)
            + aggregate_output_limits(addresses, client) + aggregate_clocks(addresses, client))


def aggregate_movement(addresses, client):
    failure = {'$size': '$bad'}
    transforms = [
        {'$set': {'a.b': failure}}, {'$set': {'a': {'b': failure}}},
        {'$set': {'r': '$a', 'bad': failure}}, {'$set': {'r': '$a.b', 'bad': failure}},
        {'$set': {'outer.r': '$a', 'bad': failure}},
        {'$project': {'r': '$a', 'bad': failure}}, {'$project': {'a.c': 1, 'bad': failure}},
        {'$replaceWith': '$bad'}, {'$replaceWith': {'r': failure}},
    ]
    queries = [{'_id': 99}, {'a.c': 99}, {'a.b': 99}, {'r': 99}, {'r.c': 99}, {'outer.r.c': 99},
               {'bad': 0, '_id': 99}, {'$or': [{'_id': 99}, {'bad': 0}]},
               {'$nor': [{'_id': 1}, {'bad': 0}]}, {'$expr': False},
               {'$expr': {'$eq': ['$$ROOT', None]}}]
    for path in ['a.c', 'r.c', 'a.0', 'a.00', 'a.01', 'a.1', 'a.-1', 'a.99999', 'r.0', 'outer.r.0']:
        queries += [{path: 99}, {'$expr': {'$eq': ['$' + path, 99]}}]
    row = {'_id': 1, 'a': {'b': 1, 'c': 2}, 'bad': 1}
    cases = [([row], [transform, {'$match': query}], batch)
             for transform, query, batch in product(transforms, queries, [0, 10])]
    for transform, tail in product(transforms, [[{'$skip': 1}], [{'$limit': 1}, {'$skip': 1}],
                                                  [{'$count': 'n'}, {'$match': {'$expr': False}}]]):
        cases.append(([row], [transform] + tail, 10))
    for source, query in product([1, [1, {'x': 1}], {'x': 1}],
                                  [{'a.0': 1}, {'a.x': 99}, {'a': 1}, {'a.0.x': 99}]):
        cases.append(([{'_id': 1, 'a': source}], [{'$set': {'a.x': 2}}, {'$match': query}], 10))
    for transform in [{'$set': {'r': '$a'}}, {'$project': {'r': '$a'}}]:
        for value in [1, None, [1, 2], [{'x': 1}, {'x': 2}], {'x': [1, 2]}]:
            for query in [{'r': 1}, {'r.x': 1}, {'r.0': 1}, {'r': {'$elemMatch': {'x': 1}}},
                          {'$expr': {'$eq': ['$r', 1]}}]:
                cases.append(([{'_id': 1, 'a': value}], [transform, {'$match': query}], 10))
    return run_cases(addresses, client, 'aggregate_movement', cases)


def aggregate_transform_errors(addresses, client):
    stages = []
    for operator in ['$set', '$addFields', '$project', '$replaceRoot', '$match']:
        stages += [{operator: operand} for operand in [None, [], 1, 'x', {}]]
    stages += [{'$unset': operand} for operand in [None, [], ['a', 1], 'a.$', '$bad', 'a..b']]
    stages += [{'$replaceRoot': {'bad': 1}}, {'$replaceRoot': {'newRoot': {}, 'bad': 1}}]
    for operator in ['$set', '$project']:
        for spec in [{'a': 1, 'a.b': 1}, {'a': 0, 'b': 1}, {'r': {'$unknown': 1}},
                     {'r': {'$size': 1}}, {'r': {'$slice': [1, 1]}}, {'r': '$$unknown'}]:
            stages.append({operator: spec})
    stages += [{'$match': {'$expr': {'$size': 1}}}, {'$match': {'$expr': {'$slice': [1, 1]}}}]
    cases = [(rows, [stage], batch) for rows, stage, batch in product([[], [{'_id': 1}]], stages, [0, 1])]
    for pair in product(stages, repeat=2):
        cases.append(([], list(pair), 0))
    return run_cases(addresses, client, 'aggregate_transform_errors', cases)


def aggregate_transform_cursors(addresses, client):
    transforms = [{'$project': {'a': 1}}, {'$project': {'a': 0}}, {'$project': {'r': '$a'}},
                  {'$project': {'r': {'$size': '$a'}}}, {'$set': {'r': 1}}, {'$set': {'r': '$a'}},
                  {'$unset': 'a'}, {'$replaceWith': '$$ROOT'}, {'$replaceWith': {'r': '$a'}}]
    pipelines = [[t] for t in transforms]
    for transform, tail in product(transforms, [[{'$limit': 1}], [{'$skip': 2}], [{'$limit': 2}, {'$count': 'n'}],
                                                  [{'$match': {'_id': 1}}], [{'$match': {'a': [1]}}]]):
        pipelines += [[transform] + tail, tail + [transform]]
    pipelines += [[{'$match': {'_id': 1}}], [{'$match': {'_id': {'$eq': 1}}}],
                  [{'$match': {'_id': 1, 'a': [1]}}], [{'$match': {'$expr': {'$size': '$a'}}}]]
    pipelines += [[a, b, {'$limit': 1}] for a, b in product(transforms[:2], repeat=2)]
    projections = [{'$project': {'r': '$a'}}, {'$project': {'r': '$r'}},
                   {'$project': {'_id': '$_id'}}, {'$project': {'r': '$a.x'}},
                   {'$project': {'r': '$a', 's': 1}}, {'$project': {'r': {'$literal': 1}}}]
    for projection, query in product(projections, [{'_id': 1}, {'_id': {'$eq': 1}}]):
        pipelines += [[projection, {'$match': query}], [{'$match': query}, projection]]
    cases = list(product(pipelines, [0, 1, 2, 10], ['none', 'drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_transform_cursors
            actual = []
            for pipeline, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [i]} for i in range(3)])
                result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}})
                trace = []
                mutated = False
                while result[0] != 'error':
                    _, cursor, rows = result
                    trace.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
                    if not cursor['id']: break
                    if not mutated:
                        if change == 'drop': db.rows.drop()
                        elif change == 'insert': db.rows.insert_one({'_id': 99, 'a': [99]})
                        mutated = True
                    result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
                if result[0] == 'error': trace.append(result)
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def aggregate_filters(addresses, client):
    values = [None, 1, Int64(1), Decimal128('1.00'), 'x', [1, 2], [{'x': 1}], {'x': 1}, Regex('x')]
    conditions = [1, None, {'$gt': 0}, {'$in': [1, None]}, {'$nin': [1]}, {'$all': [1, 2]},
                  {'$exists': False}, {'$size': 2}, {'$type': 'number'}, {'$mod': [2, 1]},
                  {'$bitsAllSet': [0]}, {'$regex': 'x'}, {'$elemMatch': {'x': 1}}, {'$not': {'$eq': 1}}]
    cases = []
    for value, path, condition in product(values, ['a', 'a.x', 'a.0'], conditions):
        cases.append(([{'_id': 1, 'source': value}], [{'$replaceWith': {'a': '$source'}}, {'$match': {path: condition}}], 10))
    for stage in ['$eq', '$ne', '$lt', '$lte', '$gt', '$gte', '$cmp', '$in']:
        expr = {stage: ['$a', ['$a'] if stage == '$in' else 1]}
        for value in values:
            cases.append(([{'_id': 1, 'source': value}], [{'$replaceWith': {'a': '$source'}}, {'$match': {'$expr': expr}}], 10))
    return run_cases(addresses, client, 'aggregate_filters', cases)


def aggregate_shared(addresses, client):
    expected = None
    pipelines = [[{'$set': {'large': ['$a', '$a', '$a']}}, {'$match': {'large': {'$size': 3}}}, {'$project': {'r': {'$size': '$large'}, '_id': 0}}],
                 [{'$set': {'large': {'a': '$a', 'b': '$a', 'c': '$a'}}}, {'$match': {'large': {'$type': 'object'}}}, {'$replaceWith': {'r': {'$type': '$large'}}}],
                 [{'$set': {'large': ['$a', '$a', '$a']}}, {'$match': {'$expr': {'$eq': ['$large', '$large']}}}, {'$unset': ['large', 'a']}]]
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_shared
            db.rows.insert_one({'_id': 1, 'a': 'x' * (8 * 1024 * 1024)})
            actual = [execute(db, pipeline) for pipeline in pipelines]
            compare(actual, expected, pipelines)
            expected = actual
    return len(pipelines)


def aggregate_source_batches(addresses, client):
    pipelines = [[{'$set': {'r': 1}}], [{'$replaceWith': '$$ROOT'}],
                 [{'$skip': 1}, {'$project': {'r': '$a'}}],
                 [{'$project': {'a': 1}}, {'$set': {'r': '$a'}}],
                 [{'$limit': 40}, {'$set': {'r': 1}}]]
    cases = list(product(pipelines, [31, 32, 33, 95, 96, 97], [1, 32, 33], ['drop', 'insert']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.aggregate_source_batches
            actual = []
            for pipeline, count, batch, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'a': [i]} for i in range(count)])
                result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}})
                trace = []
                changed = False
                while result[0] != 'error':
                    _, cursor, rows = result
                    trace.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
                    if not cursor['id']: break
                    if not changed:
                        if change == 'drop': db.rows.drop()
                        else: db.rows.insert_one({'_id': 100, 'a': [100]})
                        changed = True
                    result = reply(db, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
                if result[0] == 'error': trace.append(result)
                actual.append(trace)
            compare(actual, expected, cases)
            expected = actual
    # A source projection can fail while prefetching; a residual transform
    # evaluates only the documents requested by the outer cursor.
    failure = {'r': {'$size': '$a'}}
    rows = [{'_id': 1, 'a': []}, {'_id': 2, 'a': 1}]
    error_pipelines = [[{operator: failure}] for operator in ['$project', '$set']]
    error_pipelines += [[{'$project': failure}, {'$replaceWith': '$$ROOT'}],
                       [{'$match': {'$expr': {'$size': '$a'}}}, {'$set': {'r': 1}}],
                       [{'$skip': 0}, {'$project': failure}],
                       [{'$limit': 1}, {'$project': failure}],
                       [{'$limit': 2}, {'$project': failure}]]
    error_pipelines += [[{'$limit': 2}, {'$replaceWith': '$$ROOT'}, {'$match': {'_id': {'$gt': 0}}},
                         {'$set': failure}, {'$limit': 1}],
                        [{'$limit': 2}, {'$replaceWith': '$$ROOT'}, {'$match': {'_id': {'$gt': 0}}},
                         {'$set': failure}, {'$limit': 1}, {'$count': 'n'}]]
    errors = [(rows, pipeline, batch) for pipeline, batch in product(error_pipelines, [0, 1, 2])]
    return len(cases) + run_cases(addresses, client, 'aggregate_source_errors', errors)


def aggregate_output_limits(addresses, client):
    size = 8 * 1024 * 1024 - 128
    base_size = len(BSON.encode({'r': ['x' * size, 'x' * size], 'tail': ''}))
    targets = [16*1024*1024-1, 16*1024*1024, 16*1024*1024+1,
               16*1024*1024+16384, 16*1024*1024+16385]
    pipelines = [[{'$replaceWith': {'r': ['$a', '$a'], 'tail': {'$literal': 'x' * (target-base_size)}}}]
                 for target in targets]
    pipelines += [[{'$replaceWith': {'r': ['$a'] * count}}] for count in [3, 16]]
    pipelines += [[{'$unset': 'a'}] + [{'$replaceWith': {'r': '$$ROOT'}}] * (depth-1)
                  for depth in [127, 128, 129, 179, 180, 181, 199, 200, 201]]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.aggregate_output_limits
            db.rows.insert_one({'_id': 1, 'a': 'x' * size})
            actual = []
            for pipeline in pipelines:
                result = reply(db, {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {}})
                actual.append(result if result[0] == 'error' else
                              (bool(result[1]['id']), [len(BSON.encode(row)) for row in result[2]]))
            compare(actual, expected, pipelines)
            expected = actual
    return len(pipelines)


def aggregate_clocks(addresses, client):
    import time
    from datetime import datetime
    for address in addresses:
        with client(address) as connection:
            db = connection.aggregate_clocks
            db.rows.insert_many([{'_id': i} for i in range(3)])
            for batch in [0, 1]:
                result = reply(db, {'aggregate': 'rows', 'pipeline': [
                    {'$set': {'now': '$$NOW'}}, {'$replaceWith': {'first': '$now', 'second': '$$NOW'}}
                ], 'cursor': {'batchSize': batch}})
                observed = []
                while True:
                    assert result[0] == 'ok', result
                    observed.extend(result[2])
                    if not result[1]['id']: break
                    time.sleep(0.02)
                    result = reply(db, {'getMore': result[1]['id'], 'collection': 'rows', 'batchSize': 1})
                assert len(observed) == 3
                instant = observed[0]['first']
                assert isinstance(instant, datetime)
                assert all(row == {'first': instant, 'second': instant} for row in observed)
    return 2
