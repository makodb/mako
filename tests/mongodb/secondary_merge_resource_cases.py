"""Large merge heads and record identities across mutation and cursor cleanup."""
from itertools import product
from aggregate_cases import compare
from pymongo.errors import OperationFailure


def secondary_merge_resources(addresses, client):
    # Each source independently exceeds the 8 MiB retained-state cache in the
    # first two fixtures. The third exceeds it only when keys and record
    # references share one budget. Large IDs stay below STO's direct-key limit.
    fixtures = [('keys', 720 * 1024, 0, 12, False),
                ('records', 0, 600 * 1024, 16, False),
                ('combined', 260 * 1024, 260 * 1024, 20, True)]
    cases = list(product(fixtures, [1, -1]))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection:
            for (name, key_bytes, id_bytes, branches, multikey), direction in cases:
                database = connection.secondary_merge_resource
                prefix = 'x\x00' * (key_bytes // 2)
                identity = lambda i: 'p' * id_bytes + f'{i:04}'
                documents = [{'_id': identity(i), 'ordinal': i,
                              'a': [i % branches, branches + 1] if multikey else i % branches,
                              'b': prefix + f'{i:04}', 'payload': i}
                             for i in range(branches * 2)]
                database.rows.insert_many(documents)
                database.rows.create_index([('a', 1), ('b', 1)], name='candidate')
                command = {'find': 'rows', 'hint': 'candidate',
                           'filter': {'a': {'$in': list(range(branches))}},
                           'sort': {'b': direction}, 'batchSize': 1, 'allowDiskUse': False,
                           'projection': {'_id': 0, 'ordinal': 1, 'payload': 1}}
                cursor = database.command(command)['cursor']
                trace = [(bool(cursor['id']), cursor['firstBatch'])]
                targets = [1, 2, 3] if direction == 1 else [branches * 2 - i for i in [2, 3, 4]]
                # These are three different prefetched branches. Indexed moves
                # invalidate old keys, payload changes remain visible at FETCH,
                # and a reinserted physical key has a different incarnation.
                database.rows.update_one({'_id': identity(targets[0])}, {'$set': {'b': prefix + '9999'}})
                database.rows.update_one({'_id': identity(targets[1])}, {'$set': {'payload': 999}})
                database.rows.delete_one({'_id': identity(targets[2])})
                replacement = documents[targets[2]] | {'payload': 777}
                database.rows.insert_one(replacement)
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 3})['cursor']
                    trace.append((bool(cursor['id']), cursor['nextBatch']))
                # Open another fully prefetched set, then release it through
                # explicit cancellation or index invalidation.
                cursor = database.command(command)['cursor']
                if direction == 1:
                    killed = database.command({'killCursors': 'rows', 'cursors': [cursor['id']]})
                    trace.append(('killed', killed['cursorsKilled'] == [cursor['id']]))
                else:
                    database.rows.drop_index('candidate')
                try:
                    database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})
                    trace.append(('unexpected success',))
                except OperationFailure as error:
                    trace.append(('closed', error.code, error.details.get('codeName')))
                actual.append(trace)
                connection.drop_database(database.name)
                print('secondary_merge_resource', name, direction, 'observed', flush=True)
            compare(actual, expected, [(fixture[0], direction) for fixture, direction in cases])
            expected = actual
    print('secondary_merge_resources', len(cases), 'passed', flush=True)
    return len(cases)


def secondary_merge_oversized_keys(addresses, client):
    # Overlapping paths repeat a value in a compound key. Escaping its NULs
    # produces an ordered key above 16 MiB from a valid 5 MiB document.
    prefix = '\x00' * (5 * 1024 * 1024)
    expected = None
    for address in reversed(addresses):
        actual = []
        # The full reference run exceeded 30 seconds building this oversized
        # index. Allow that resource operation time to complete.
        with client(address, socketTimeoutMS=300000) as connection:
            for direction in [1, -1]:
                database = connection.secondary_merge_oversized
                database.rows.insert_many([{'_id': i, 'p': i % 2, 'a': {'payload': prefix + str(i)}}
                                           for i in range(4)])
                database.rows.create_index([('p', 1), ('a', 1), ('a.payload', 1)], name='candidate')
                cursor = database.command({'find': 'rows', 'hint': 'candidate',
                                           'filter': {'p': {'$in': [0, 1]}}, 'sort': {'a': direction},
                                           'batchSize': 1, 'projection': {'_id': 1}, 'allowDiskUse': False})['cursor']
                trace = [(bool(cursor['id']), cursor['firstBatch'])]
                target = 1 if direction == 1 else 2
                database.rows.update_one({'_id': target}, {'$set': {'a.payload': prefix + '9'}})
                while cursor['id']:
                    cursor = database.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                    trace.append((bool(cursor['id']), cursor['nextBatch']))
                actual.append(trace)
                connection.drop_database(database.name)
                print('secondary_merge_oversized_keys', direction, 'observed', flush=True)
            compare(actual, expected, [1, -1])
            expected = actual
    print('secondary_merge_oversized_keys', len(expected), 'passed', flush=True)
    return len(expected)
