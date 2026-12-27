"""Secondary hints used by aggregation source queries and residual pipelines."""
from itertools import product

from aggregate_cases import compare
from cursor_batch_cases import trace


def pipelines():
    return [
        [], [{'$match': {'p': 1}}], [{'$match': {'p': {'$in': [0, 2]}}}],
        [{'$match': {'_id': 4}}], [{'$match': {'p': {'$in': []}}}],
        [{'$skip': 1}, {'$limit': 2}], [{'$match': {'p': 1}}, {'$sort': {'v': 1}}],
        [{'$sort': {'p': 1, 'v': -1}}], [{'$sort': {'p': -1, 'v': 1}}],
        [{'$sort': {'v': 1}}], [{'$match': {'p': {'$in': [0, 2]}}}, {'$sort': {'v': 1}}],
        [{'$project': {'_id': 1}}], [{'$project': {'p': 1, 'v': 1}}],
        [{'$match': {'p': 1}}, {'$project': {'_id': 1}}],
        [{'$match': {'p': 1}}, {'$skip': 1}, {'$limit': 1}],
        [{'$match': {'p': 1}}, {'$sort': {'v': 1}}, {'$limit': 1}],
        [{'$match': {'p': {'$in': [0, 2]}}}, {'$sort': {'v': -1}}, {'$skip': 1}, {'$limit': 2}],
        [{'$project': {'x': {'$ifNull': ['$v', 1]}, 'p': 1}}, {'$match': {'x': {'$gt': 5}}}],
        [{'$set': {'x': '$v'}}, {'$sort': {'x': -1}}, {'$limit': 3}],
        [{'$unwind': '$a'}], [{'$count': 'n'}],
        [{'$match': {'p': {'$gte': 1}}}, {'$count': 'n'}],
        [{'$match': {'p': 1}}, {'$project': {'_id': 0, 'x': {'$literal': 1}}}],
        [{'$limit': 2}, {'$project': {'_id': 0, 'x': {'$literal': 1}}}],
    ]


def secondary_aggregate_hints(addresses, client):
    total = 0
    commands = [{'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint,
                 'cursor': {'batchSize': batch}}
                for hint, pipeline, batch in product(
                    ['candidate', {'p': 1, 'v': -1}, {'p': -1}, 'missing'], pipelines(), [0, 1, 2, 101])]
    for state in ['missing', 'ready', 'sparse', 'hidden', 'ambiguous']:
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_aggregate_hints
                connection.drop_database(database.name)
                if state != 'missing':
                    database.rows.insert_many([{'_id': i, 'p': i % 3, 'v': 10-i, 'a': [i, i+1]}
                                               for i in range(8)] + [{'_id': 8, 'a': []}])
                    options = {state: True} if state in ['sparse', 'hidden'] else {}
                    database.rows.create_index([('p', 1), ('v', -1)], name='candidate', **options)
                    if state == 'ambiguous':
                        database.rows.create_index([('p', 1), ('v', -1)], name='alternative', sparse=True)
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(state, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
        print('secondary_aggregate_hints', state, len(commands), 'passed', flush=True)
    return total


def secondary_aggregate_multikey(addresses, client):
    total = 0
    queries = [{}, {'p': 1}, {'p': {'$in': [0, 2]}}, {'p': {'$gte': 1}},
               {'p': 1, 'v': {'$gte': 4}}, {'p': {'$elemMatch': {'$eq': 1}}}]
    sorts = [None, {'v': 1}, {'v': -1}, {'p': 1, 'v': 1}, {'_id': -1}]
    tails = [[], [{'$project': {'_id': 1}}], [{'$skip': 1}, {'$limit': 2}], [{'$count': 'n'}]]
    commands = []
    for query, sort, tail, batch in product(queries, sorts, tails, [0, 1, 3]):
        pipeline = [{'$match': query}]
        if sort is not None:
            pipeline.append({'$sort': sort})
        commands.append({'aggregate': 'rows', 'pipeline': pipeline + tail,
                         'hint': 'candidate', 'cursor': {'batchSize': batch}})
    for ascending, descending in product([1, -1], [1, -1]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_aggregate_multikey
                connection.drop_database(database.name)
                database.rows.insert_many([{'_id': i, 'p': [i % 3, i % 3 + 4], 'v': 10-i}
                                           for i in range(8)])
                database.rows.create_index([('p', ascending), ('v', descending)], name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(ascending, descending, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
        print('secondary_aggregate_multikey', ascending, descending, len(commands), 'passed', flush=True)
    return total


def secondary_aggregate_lifetimes(addresses, client):
    from aggregate_cases import reply
    from bson import BSON

    variants = [[], [{'$project': {'_id': 1}}], [{'$set': {'x': '$v'}}],
                [{'$unwind': '$a'}], [{'$count': 'n'}],
                [{'$limit': 3}, {'$set': {'x': '$v'}}], [{'$sort': {'p': 1, 'v': -1}}],
                [{'$sort': {'v': 1}}], [{'$sort': {'v': 1}}, {'$set': {'x': '$v'}}]]
    cases = list(product([4, 40], variants, [0, 1, 4],
                         ['drop_used', 'drop_other', 'recreate', 'drop_collection', 'rename']))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.secondary_aggregate_lifetimes
            for count, pipeline, first, action in cases:
                connection.drop_database(database.name)
                database.rows.insert_many([{'_id': i, 'p': i % 3, 'v': count-i, 'a': [i, i+1]}
                                           for i in range(count)])
                database.rows.create_index([('p', 1), ('v', -1)], name='candidate')
                database.rows.create_index([('v', 1)], name='other')
                opened = reply(database, {'aggregate': 'rows', 'pipeline': pipeline,
                                         'hint': 'candidate', 'cursor': {'batchSize': first}})
                if action == 'drop_collection':
                    database.rows.drop()
                elif action == 'rename':
                    database.rows.rename('renamed')
                else:
                    database.rows.drop_index('other' if action == 'drop_other' else 'candidate')
                    if action == 'recreate':
                        database.rows.create_index([('p', 1), ('v', -1)], name='candidate')
                result = []
                current = opened
                while current[0] != 'error':
                    _, cursor, rows = current
                    result.append((bool(cursor['id']), [BSON.encode(row) for row in rows]))
                    if not cursor['id']:
                        break
                    current = reply(database, {'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 3})
                    if current[0] == 'error':
                        disposed = database.command({'killCursors': 'rows', 'cursors': [cursor['id']]})
                        assert disposed['cursorsNotFound'] == [cursor['id']], disposed
                if current[0] == 'error':
                    result.append(current)
                actual.append(result)
            connection.drop_database(database.name)
        compare(actual, expected, cases)
        expected = actual
    return len(cases)


def secondary_aggregate_depth(addresses, client):
    from insert_growth_cases import sequence_database
    from secondary_depth_cases import PATTERNS, read
    from wire_depth_cases import nested

    expected = None
    queries = [{}, {'p': {'$lt': 1}}, {'p': {'$gt': 1}}, {'p': {'$in': [0, 2]}}, {'p': {'$ne': 1}}]
    for address in reversed(addresses):
        actual = []
        with client(address) as connection, sequence_database(address, 'secondary_aggregate_depth') as wire:
            database = connection.secondary_aggregate_depth
            for pattern in PATTERNS:
                database.rows.drop()
                assert wire.command({'insert': 'rows', 'documents': [
                    {'_id': 1, 'p': 0, 'v': nested('scope', 99, 1)},
                    {'_id': 2, 'p': 1, 'v': nested('scope', 100, 1)},
                    {'_id': 3, 'p': 2, 'v': nested('scope', 99, 1)},
                ]})['n'] == 3
                database.command({'createIndexes': 'rows', 'indexes': [{'key': pattern, 'name': 'candidate'}]})
                for query, sort, first, limit in product(queries, [None, {'p': 1}, {'p': -1}], [0, 1], [None, 1]):
                    pipeline = [{'$match': query}]
                    if sort is not None:
                        pipeline.append({'$sort': sort})
                    if limit is not None:
                        pipeline.append({'$limit': limit})
                    pipeline.append({'$project': {'_id': 1}})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': 'candidate', 'cursor': {'batchSize': first}}
                    result = read(database, command)
                    if expected is not None:
                        assert result == expected[len(actual)], (pattern, command, result, expected[len(actual)])
                    actual.append(result)
        expected = actual
    return len(expected)


def secondary_aggregate_trials(addresses, client):
    from itertools import groupby
    from secondary_trial_cases import trial_fixture_cases

    tails = [[], [{'$project': {'_id': 1}}], [{'$skip': 1}, {'$limit': 2}],
             [{'$limit': 3}, {'$skip': 1}, {'$project': {'_id': 1}}],
             [{'$count': 'n'}], [{'$set': {'x': {'$literal': 1}}}]]
    total = 0
    for _, group in groupby(trial_fixture_cases(), key=lambda case: case['group']):
        group = list(group)
        definition = group[0]
        commands = [{'aggregate': 'rows', 'pipeline': [{'$match': case['query']}] + tail,
                     'hint': 'candidate', 'cursor': {'batchSize': first}}
                    for case, tail, first in product(group, tails, [0, 1, 100])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_aggregate_trials
                connection.drop_database(database.name)
                database.rows.insert_many(definition['documents'])
                database.rows.create_index(list(definition['pattern'].items()), name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(definition['group'], command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    return total


def secondary_aggregate_trial_mutations(addresses, client):
    tails = [[], [{'$project': {'_id': 1, 'payload': 1}}], [{'$skip': 1}, {'$limit': 2}],
             [{'$limit': 102}, {'$skip': 1}], [{'$set': {'x': {'$literal': 1}}}], [{'$count': 'n'}]]
    cases = list(product([1, -1], [0, 1], [8, 240], tails, ['payload', 'move', 'reinsert']))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.secondary_aggregate_trial_mutations
            for direction, first, count, tail, action in cases:
                connection.drop_database(database.name)
                arrays = [[1, 10], [0, 12], [1, 9], [0, 11]]
                database.rows.insert_many([{'_id': i, 'a': arrays[i % 4], 'b': i % 7, 'payload': 'before'}
                                           for i in range(count)])
                database.rows.create_index([('a', direction), ('b', -direction)], name='candidate')
                cursor = database.command({'aggregate': 'rows',
                    'pipeline': [{'$match': {'a': {'$lt': 2, '$gt': 8}}}] + tail,
                    'hint': 'candidate', 'cursor': {'batchSize': first}})['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                if action == 'payload':
                    database.rows.update_many({}, {'$set': {'payload': 'after'}})
                elif action == 'move':
                    database.rows.update_many({'_id': {'$mod': [3, 0]}}, {'$set': {'a': [-1, 13], 'payload': 'moved'}})
                else:
                    database.rows.delete_many({'_id': {'$mod': [3, 0]}})
                    database.rows.insert_many([{'_id': i, 'a': [-1, 13], 'b': i % 7, 'payload': 'new'}
                                               for i in range(0, count, 3)])
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 3})['cursor']
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
            connection.drop_database(database.name)
        compare(actual, expected, cases)
        expected = actual
    return len(cases)


def secondary_aggregate_source_bytes(addresses, client):
    from hashlib import sha256
    from bson import BSON

    pipelines = [[], [{'$set': {'x': '$tag'}}], [{'$project': {'_id': 1, 'tag': 1}}],
                 [{'$project': {'_id': 0, 'x': {'$literal': 1}}}],
                 [{'$set': {'alias': '$payload'}}], [{'$sort': {'p': 1, 'v': -1}}],
                 [{'$sort': {'v': 1}}, {'$set': {'x': '$tag'}}]]
    cases = list(product([1024 * 1024, 3 * 1024 * 1024], pipelines, [0, 1]))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.secondary_aggregate_source_bytes
            for size, pipeline, first in cases:
                connection.drop_database(database.name)
                database.rows.insert_many([{'_id': i, 'p': i % 3, 'v': 10-i, 'tag': 'before',
                                            'payload': 'x' * size} for i in range(8)])
                database.rows.create_index([('p', 1), ('v', -1)], name='candidate')
                cursor = database.command({'aggregate': 'rows', 'pipeline': pipeline,
                                           'hint': 'candidate', 'cursor': {'batchSize': first}})['cursor']
                result = []
                def record(batch):
                    digest = sha256()
                    for row in batch:
                        digest.update(BSON.encode(row))
                    return bool(cursor['id']), len(batch), digest.hexdigest()
                result.append(record(cursor['firstBatch']))
                database.rows.update_many({}, {'$set': {'tag': 'after'}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 3})['cursor']
                    result.append(record(cursor['nextBatch']))
                actual.append(result)
            connection.drop_database(database.name)
        compare(actual, expected, cases)
        expected = actual
    return len(cases)


def secondary_aggregate_sort_mutations(addresses, client):
    cases = list(product([False, True], [1, -1], [{}, {'p': {'$gte': 1}}, {'tag': 'before'}],
                         [[], [{'$project': {'_id': 1}}], [{'$set': {'x': '$tag'}}]], [0, 1],
                         ['payload', 'key', 'delete', 'reinsert']))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            database = connection.secondary_aggregate_sort_mutations
            for multikey, direction, query, tail, first, action in cases:
                connection.drop_database(database.name)
                def row(i):
                    return {'_id': i, 'p': [i % 3, i % 3 + 4] if multikey else i % 3,
                            'v': 10-i, 'tag': 'before'}
                database.rows.insert_many([row(i) for i in range(8)])
                database.rows.create_index([('p', direction), ('v', -direction)], name='candidate')
                cursor = database.command({'aggregate': 'rows',
                    'pipeline': [{'$match': query}, {'$sort': {'v': 1}}] + tail,
                    'hint': 'candidate', 'cursor': {'batchSize': first}})['cursor']
                result = [(bool(cursor['id']), cursor['firstBatch'])]
                if action == 'payload':
                    database.rows.update_many({}, {'$set': {'tag': 'after'}})
                elif action == 'key':
                    database.rows.update_many({'_id': {'$mod': [2, 0]}}, {'$set': {'p': 9, 'v': -1, 'tag': 'moved'}})
                else:
                    database.rows.delete_many({'_id': {'$mod': [2, 0]}})
                    if action == 'reinsert':
                        database.rows.insert_many([row(i) | {'tag': 'new'} for i in range(0, 8, 2)])
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 3})['cursor']
                    result.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(result)
            connection.drop_database(database.name)
        compare(actual, expected, cases)
        expected = actual
    return len(cases)
