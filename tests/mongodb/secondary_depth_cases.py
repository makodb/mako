"""Deep secondary values: accepted writes, BSON key decoding and cursor errors."""
from bson import Code, MaxKey, MinKey
from pymongo.errors import OperationFailure

from insert_growth_cases import sequence_database
from update_cases import outcome
from wire_depth_cases import nested


PATTERNS = [
    {'v': 1}, {'v': -1}, {'p': 1, 'v': 1}, {'p': -1, 'v': -1},
    {'v': 1, 'p': -1}, {'v': -1, 'p': 1},
]


def read(database, command):
    ids, batches = [], []
    phase = 'find'
    cursor = None
    try:
        cursor = database.command(command)['cursor']
        ids.extend(row['_id'] for row in cursor['firstBatch'])
        batches.append(len(cursor['firstBatch']))
        while cursor['id']:
            phase = 'getMore'
            cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
            ids.extend(row['_id'] for row in cursor['nextBatch'])
            batches.append(len(cursor['nextBatch']))
        return ('rows', ids, batches)
    except OperationFailure as error:
        if cursor and cursor['id']:
            killed = database.command({'killCursors': 'rows', 'cursors': [cursor['id']]})
            assert killed['cursorsNotFound'] == [cursor['id']], killed
        return ('error', phase, error.code, ids, batches)


def secondary_depth_cases(addresses, client):
    values = [
        ('scope99', nested('scope', 99, 1)),
        ('scope99empty', nested('scope', 99, {})),
        ('scope100', nested('scope', 100, 1)),
        ('scope99object1', nested('scope', 99, {'a': 1})),
        ('scope99object2', nested('scope', 99, {'a': {'b': 1}})),
        ('scope99emptyobject2', nested('scope', 99, {'a': {}})),
        ('object179', nested('object', 179, 1)),
        ('array179', nested('array', 179, 1)),
    ]
    queries = [
        {}, {'p': 1}, {'p': 0}, {'p': 2}, {'p': {'$lt': 1}}, {'p': {'$gt': 1}},
        {'v': {'$type': 'javascriptWithScope'}}, {'v': {'$lt': Code('w', {})}},
        {'v': {'$gt': Code('z', {})}}, {'v': {'$lt': MaxKey()}}, {'v': {'$gte': MinKey()}},
    ]
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection, sequence_database(address, 'secondary_depth') as wire:
            database = connection.secondary_depth
            for pattern in PATTERNS:
                for mode in ['before', 'after', 'unique-before', 'unique-after']:
                    for label, value in values:
                        database.rows.drop()
                        definition = {'key': pattern, 'name': 'candidate', 'unique': mode.startswith('unique')}
                        before = outcome(database, {'createIndexes': 'rows', 'indexes': [definition]}) if mode.endswith('before') else None
                        inserted = outcome(wire, {'insert': 'rows', 'documents': [{'_id': 1, 'p': 1, 'v': value}]})
                        assert inserted == {'n': 1, 'ok': 1.0}, (pattern, mode, label, inserted)
                        after = outcome(database, {'createIndexes': 'rows', 'indexes': [definition]}) if mode.endswith('after') else None
                        assert (before or after) == {'ok': 1.0}, (pattern, mode, label, before, after)
                        trace = [read(database, {'find': 'rows', 'filter': query,
                                                'hint': 'candidate', 'projection': {'_id': 1},
                                                'batchSize': batch}) for query in queries for batch in [0, 1]]
                        trace.append(read(database, {'find': 'rows', 'hint': {'$natural': 1}, 'projection': {'_id': 1}}))
                        result = (before, inserted, after, trace)
                        if expected is not None:
                            assert result == expected[len(actual)], (pattern, mode, label, result, expected[len(actual)])
                        actual.append(result)
                print('secondary_depth_pattern', pattern, len(actual), 'checked', flush=True)
            expected = actual
    return len(expected)


def secondary_depth_cursors(addresses, client):
    expected = None
    queries = [{}, {'p': {'$lt': 1}}, {'p': {'$gt': 1}}, {'p': {'$in': [0, 2]}}, {'p': {'$ne': 1}}]
    for address in reversed(addresses):
        actual = []
        with client(address) as connection, sequence_database(address, 'secondary_depth_cursors') as wire:
            database = connection.secondary_depth_cursors
            for pattern in PATTERNS:
                database.rows.drop()
                assert wire.command({'insert': 'rows', 'documents': [
                    {'_id': 1, 'p': 0, 'v': nested('scope', 99, 1)},
                    {'_id': 2, 'p': 1, 'v': nested('scope', 100, 1)},
                    {'_id': 3, 'p': 2, 'v': nested('scope', 99, 1)},
                ]})['n'] == 3
                database.command({'createIndexes': 'rows', 'indexes': [{'key': pattern, 'name': 'candidate'}]})
                for query in queries:
                    for sort in [None, {'p': 1}, {'p': -1}]:
                        for batch in [0, 1]:
                            for limit in [None, 1]:
                                command = {'find': 'rows', 'filter': query, 'hint': 'candidate',
                                           'projection': {'_id': 1}, 'batchSize': batch}
                                if sort is not None:
                                    command['sort'] = sort
                                if limit is not None:
                                    command['limit'] = limit
                                result = read(database, command)
                                if expected is not None:
                                    assert result == expected[len(actual)], (pattern, command, result, expected[len(actual)])
                                actual.append(result)
                print('secondary_depth_cursors_pattern', pattern, len(actual), 'checked', flush=True)
            expected = actual
    return len(expected)
