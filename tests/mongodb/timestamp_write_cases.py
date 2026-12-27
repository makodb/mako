"""Empty BSON timestamp preparation, clock consumption and stored field order."""
from concurrent.futures import ThreadPoolExecutor
from copy import deepcopy
from itertools import permutations

from bson import BSON, Code, ObjectId, Regex, Timestamp

from update_cases import outcome


ZERO = Timestamp(0, 0)


def cases():
    result = []

    def add(label, command, ticks, source=()):
        result.append((label, list(source), command, ticks))

    fields = [('z', ZERO), ('a', ZERO), ('_id', ZERO),
              ('nested', {'t': ZERO, 'array': [ZERO, {'t': ZERO}]}),
              ('nonzero', Timestamp(0, 1))]
    for index, order in enumerate(permutations(fields)):
        add(('insert-order', index), {'insert': 'rows', 'documents': [dict(order)]}, 2)
        add(('replace-order', index), {'update': 'rows', 'updates': [
            {'q': {'_id': ZERO}, 'u': dict(order)}]}, 2, [{'_id': ZERO}])

    for document in [
        {'a': ZERO, 'b': ZERO},
        {'_id': 1, '0': ZERO, '10': ZERO, '2': ZERO, 'a': ZERO},
        {'_id': {'t': ZERO}, 'a': [ZERO], 'b': {'t': ZERO}},
        {'_id': 1, 'code': Code('return t', {'t': ZERO}), 'a': ZERO},
        {'_id': 1, 'a': Timestamp(1, 0), 'b': Timestamp(0, 1), 'c': Timestamp(2**32-1, 2**32-1)},
    ]:
        count = sum(value == ZERO for name, value in document.items() if name != '_id')
        for bypass in [None, False, True]:
            options = {} if bypass is None else {'bypassEmptyTsReplacement': bypass}
            add(('insert-values', document, bypass),
                {'insert': 'rows', 'documents': [document], **options}, 0 if bypass else count)

    for source in [[], [{'_id': 1, 'a': 7}], [{'_id': 2, 'a': 7}]]:
        for kind, mutation in [
            ('replacement', {'b': ZERO, 'a': ZERO}),
            ('modifier', {'$set': {'b': ZERO, 'a': ZERO}}),
            ('pipeline', [{'$set': {'b': {'$literal': ZERO}, 'a': {'$literal': ZERO}}}]),
        ]:
            for upsert in [False, True]:
                for bypass in [None, False, True]:
                    options = {} if bypass is None else {'bypassEmptyTsReplacement': bypass}
                    add(('update-kind', kind, upsert, bypass, source), {'update': 'rows',
                        'updates': [{'q': {'_id': 1}, 'u': mutation, 'upsert': upsert}], **options},
                        2 if kind == 'replacement' and not bypass else 0, source)

    for value in [True, False, 0, 1, None, 'yes', [], {}]:
        for strict in [False, True]:
            options = {'bypassEmptyTsReplacement': value, 'apiVersion': '1', 'apiStrict': strict}
            ticks = int(value is False and not strict)
            add(('insert-option', value, strict), {'insert': 'rows',
                'documents': [{'_id': 1, 'a': ZERO}], **options}, ticks)
            add(('update-option', value, strict), {'update': 'rows',
                'updates': [{'q': {}, 'u': {'a': ZERO}}], **options}, ticks, [{'_id': 1}])

    for source in [[], [{'_id': 1}]]:
        for query in [{}, {'_id': 1}, {'_id': 2}, {'$unknown': 1}]:
            for mutation in [{'a': ZERO, '_id': []}, {'a': ZERO, '_id': 2},
                             {'a': ZERO, '$bad': 1}, {'a': ZERO, 'nested': {'t': ZERO}}]:
                for upsert in [False, True]:
                    add(('replace-error', query, mutation, upsert, source), {'update': 'rows',
                        'updates': [{'q': query, 'u': mutation, 'upsert': upsert}]}, 1, source)
        for options, ticks in [({'multi': True}, 0), ({'arrayFilters': [{'$bad': 1}]}, 0),
                               ({'arrayFilters': [{'i': 1}]}, 1), ({'arrayFilters': []}, 1)]:
            add(('replace-parse', options, source), {'update': 'rows',
                'updates': [{'q': {}, 'u': {'a': ZERO}, **options}]}, ticks, source)

    for ordered in [True, False]:
        for ids in [[1, 1, 2], [1, [], 2], [[], 1, 2], [1, 1, [], 2], [1, [], 1, 2]]:
            for existing in [False, True]:
                # Invalid input ends preparation; duplicate keys fail later,
                # after every valid document in that group consumed its ticks.
                if ordered and [] in ids:
                    ticks = ids.index([])
                else:
                    ticks = sum(identifier != [] for identifier in ids)
                add(('insert-failures', ids, ordered, existing), {'insert': 'rows',
                    'documents': [{'_id': identifier, 'a': ZERO} for identifier in ids],
                    'ordered': ordered}, ticks, [{'_id': 1}] if existing else [])
        for bad_id in [[], Regex('x'), {'$bad': 1}]:
            add(('insert-id', bad_id, ordered), {'insert': 'rows', 'documents': [
                {'a': ZERO, '_id': bad_id}, {'_id': 2, 'a': ZERO}], 'ordered': ordered},
                0 if ordered else 1)
        for first in [{'q': {'$unknown': 1}, 'u': {'a': ZERO}},
                      {'q': {}, 'u': {'a': ZERO, '_id': 2}},
                      {'q': {}, 'u': {'$bad': {'a': ZERO}}}]:
            initial = int(not next(iter(first['u'])).startswith('$'))
            add(('update-batch', first, ordered), {'update': 'rows', 'ordered': ordered,
                'updates': [first, {'q': {}, 'u': {'b': ZERO, 'a': ZERO}},
                            {'q': {}, 'u': {'$currentDate': {'t': {'$type': 'timestamp'}}}}]},
                initial + (0 if ordered else 3), [{'_id': 1}])

    for count in [499, 500, 501, 999, 1000, 1001]:
        for failure_at in [0, 499]:
            documents = [{'_id': index, 'a': ZERO} for index in range(count)]
            ticks = min(count, (failure_at // 500 + 1) * 500)
            add(('insert-count-boundary', count, failure_at), {'insert': 'rows',
                'documents': documents}, ticks, [{'_id': failure_at}])
    for length in [131071, 131072, 131073, 262143, 262144, 262145]:
        for existing in [False, True]:
            document = {'_id': 1, 'a': ZERO, 'pad': ''}
            document['pad'] = 'x' * (length - len(BSON.encode(document)))
            assert len(BSON.encode(document)) == length
            ticks = (1 if length >= 262144 else (2 if length * 2 >= 262144 else 3))
            if not existing:
                ticks = max(2, ticks)
            add(('insert-byte-boundary', length, existing), {'insert': 'rows', 'documents': [
                document, document, {'_id': 3, 'a': ZERO}]}, ticks, [{'_id': 1}] if existing else [])
    return result


def timestamp_write_cases(addresses, client):
    matrix = cases()
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as connection, client(address) as clock_connection:
            database = connection.timestamp_writes
            database.drop_collection('clock')
            database.clock.insert_one({'_id': 1})

            def tick():
                clock_connection.timestamp_writes.clock.update_one({}, {
                    '$currentDate': {'t': {'$type': 'timestamp'}}})
                return database.clock.find_one({})['t']

            for index, (label, source, command, ticks) in enumerate(matrix):
                for _ in range(8):
                    database.rows.drop()
                    if source:
                        database.rows.insert_many(deepcopy(source))
                    before = tick()
                    reply = outcome(database, deepcopy(command))
                    # Reading the expression snapshot does not advance the wall
                    # clock after a slow group has finished its storage writes.
                    after = database.command({'find': 'clock', 'projection': {
                        't': '$$CLUSTER_TIME'}, 'limit': 1})['cursor']['firstBatch'][0]['t']
                    if before.time == after.time:
                        break
                else:
                    raise AssertionError(('timestamp window crossed repeatedly', label))
                consumed = after.inc - before.inc
                assert consumed == ticks, (address, index, label, consumed, ticks, reply)

                def normalize(value):
                    if isinstance(value, Timestamp) and before < value <= after:
                        return Timestamp(1, value.inc - before.inc)
                    if isinstance(value, ObjectId):
                        return ObjectId('000000000000000000000001')
                    if isinstance(value, Code) and value.scope is not None:
                        return Code(str(value), normalize(value.scope))
                    if isinstance(value, dict):
                        return {name: normalize(child) for name, child in value.items()}
                    if isinstance(value, list):
                        return [normalize(child) for child in value]
                    return value

                rows = sorted(BSON.encode(normalize(row)) for row in database.rows.find({}))
                observation = (normalize(reply), rows, consumed)
                if expected is not None:
                    assert observation == expected[index], (index, label, observation, expected[index])
                actual.append(observation)
        expected = actual
    return len(matrix)


def timestamp_write_concurrency(addresses, client):
    for address in addresses:
        with client(address) as connection:
            database = connection.timestamp_parallel
            database.rows.drop()
            database.rows.insert_many([{'_id': index} for index in range(8)])

            def write(index):
                with client(address) as worker:
                    rows = worker.timestamp_parallel.rows
                    rows.insert_one({'_id': index + 100, 'b': ZERO, 'a': ZERO})
                    rows.replace_one({'_id': index}, {'b': ZERO, 'a': ZERO})
                    rows.update_one({'_id': index}, {'$currentDate': {'c': {'$type': 'timestamp'}}})

            with ThreadPoolExecutor(max_workers=8) as pool:
                list(pool.map(write, range(8)))
            rows = list(database.rows.find({}))
            assert len(rows) == 16
            stamps = []
            for row in rows:
                assert ZERO < row['b'] < row['a']
                stamps.extend([row['b'], row['a']])
                if 'c' in row:
                    assert row['a'] < row['c']
                    stamps.append(row['c'])
            assert len(set(stamps)) == 40
            for direction in [1, -1]:
                database.command({'createIndexes': 'rows', 'indexes': [
                    {'key': {'a': direction}, 'name': f'a_{direction}'}]})
                for row in rows:
                    actual = list(database.rows.find({'a': row['a']}).hint(f'a_{direction}'))
                    assert actual == [row]
    return 33
