"""Count limits, typed batch options and byte budgets across cursor executors."""
from hashlib import sha256
from itertools import product

from bson import BSON, Binary, Decimal128, Int64, Regex
from aggregate_cases import compare, reply

OMITTED = object()
KINDS = ['find', 'find_sort', 'aggregate', 'aggregate_sort', 'residual_sort', 'catalog']


def opening(kind, batch=OMITTED):
    if kind.startswith('find'):
        command = {'find': 'rows'}
        if kind == 'find_sort': command['sort'] = {'rank': 1}
        if batch is not OMITTED: command['batchSize'] = batch
        return command
    if kind == 'catalog':
        command = {'listCollections': 1, 'nameOnly': True}
        if batch is not OMITTED: command['cursor'] = {'batchSize': batch}
        return command
    pipeline = []
    if kind == 'residual_sort': pipeline.append({'$set': {'rank': '$_id'}})
    if kind != 'aggregate': pipeline.append({'$sort': {'rank': 1}})
    return {'aggregate': 'rows', 'pipeline': pipeline,
            'cursor': {} if batch is OMITTED else {'batchSize': batch}}


def continuation(cursor, batch=OMITTED):
    command = {'getMore': cursor['id'], 'collection': cursor['ns'].split('.', 1)[1]}
    if batch is not OMITTED: command['batchSize'] = batch
    return command


def cancel(db, cursor):
    if cursor and cursor['id']:
        db.command({'killCursors': cursor['ns'].split('.', 1)[1], 'cursors': [cursor['id']]})


def trace(db, command, batch=OMITTED, unordered=False):
    result = reply(db, command)
    batches, documents = [], []
    while result[0] != 'error':
        _, cursor, rows = result
        encoded = [BSON.encode(row) for row in rows]
        if unordered:
            documents.extend(encoded)
            batches.append((bool(cursor['id']), len(rows)))
        else:
            digest = sha256()
            for row in encoded: digest.update(row)
            batches.append((bool(cursor['id']), len(rows), digest.hexdigest()))
        if not cursor['id']: break
        result = reply(db, continuation(cursor, batch))
        if result[0] == 'error': cancel(db, cursor)
    if result[0] == 'error': batches.append(result)
    if unordered:
        digest = sha256()
        for row in sorted(documents): digest.update(row)
        batches.append(digest.hexdigest())
    return batches


def large_counts(addresses, client):
    cases = list(product(KINDS, [OMITTED, 0, 1001, 1501, 2000, Int64(2**63-1)],
                         [OMITTED, 0, 1001]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.cursor_large_batches
            catalog = connection.cursor_large_catalog
            db.rows.drop()
            db.rows.insert_many([{'_id': i, 'rank': 1501-i} for i in range(1501)])
            for i in range(1501): catalog.command({'create': f'c{i:04}'})
            actual = [trace(catalog if kind == 'catalog' else db, opening(kind, first), more,
                            unordered=kind in ['find', 'aggregate', 'catalog'])
                      for kind, first, more in cases]
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def typed_batches(addresses, client):
    values = [OMITTED, None, False, True, -1, -0.5, -0.0, 0, 0.5, 1, 1.5, 2.5,
              Int64(2**63-1), float(2**63), float('nan'), float('inf'), float('-inf'),
              '', '1', {}, [], Binary(b'1'), Regex('1')]
    values += [Decimal128(value) for value in ['0.5', '-0.5', '1.5', '2.5', '-1',
               'NaN', 'sNaN', 'Infinity', '-Infinity', '1E-6176', '1E5000', '9223372036854775807']]
    cases = [('first', kind, value) for kind, value in product(['find', 'aggregate', 'catalog'], values)]
    cases += [('more', kind, value) for kind, value in product(KINDS, values)]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.cursor_typed_batches
            catalog = connection.cursor_typed_catalog
            db.rows.drop()
            db.rows.insert_many([{'_id': i, 'rank': 3-i} for i in range(3)])
            for i in range(3): catalog.command({'create': f'c{i}'})
            actual = []
            for phase, kind, value in cases:
                database = catalog if kind == 'catalog' else db
                if phase == 'first':
                    actual.append(trace(database, opening(kind, value), unordered=kind == 'catalog'))
                    continue
                opened = reply(database, opening(kind, 0))
                assert opened[0] == 'ok' and opened[1]['id'], opened
                cursor = opened[1]
                result = reply(database, continuation(cursor, value))
                if result[0] == 'error':
                    retry = reply(database, continuation(cursor, 1))
                    actual.append((result, retry if retry[0] == 'error' else (bool(retry[1]['id']), len(retry[2]))))
                    if retry[0] == 'ok': cursor = retry[1]
                else:
                    cursor = result[1]
                    # Catalog order is unspecified; only batch count is compared
                    # here. large_counts checks the complete catalog contents.
                    actual.append((bool(cursor['id']), len(result[2])))
                cancel(database, cursor)
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def byte_batches(addresses, client):
    maximum = 16*1024*1024
    sizes = [[maximum], [maximum-1], [maximum//2, maximum//2],
             [maximum//2, maximum//2+1], [maximum//2-32]*3, [4096]*4200]
    # These pairs distinguish find's first-batch resume-token reserve from
    # aggregation and the one-byte shorter nextBatch response field.
    sizes += [[maximum//2, maximum//2-overhead] for overhead in [55, 56, 57, 59, 60, 61, 62]]
    cases = list(product(range(len(sizes)), KINDS[:-1], [OMITTED, 0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.cursor_byte_batches
            actual, current = [], None
            for index, kind, first in cases:
                if current != index:
                    db.rows.drop()
                    rows = []
                    for i, size in enumerate(sizes[index]):
                        row = {'_id': i, 'rank': i, 'payload': ''}
                        row['payload'] = 'x'*(size-len(BSON.encode(row)))
                        rows.append(row)
                    db.rows.insert_many(rows)
                    current = index
                actual.append(trace(db, opening(kind, first), unordered=kind in ['find', 'aggregate']))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def cursor_envelopes(addresses, client):
    options = [None, True, 1, '', [], {}, {'unknown': 1},
               {'batchSize': -1, 'unknown': 1}, {'unknown': 1, 'batchSize': -1}, {'batchSize': None}]
    cases = []
    for kind, value in product(['aggregate', 'catalog'], options):
        command = opening(kind)
        command['cursor'] = value
        cases.append(command)
    for identifier, batch in product([None, False, 0, 1, Int64(0), Int64(-1), Int64(1),
                                      1.0, Decimal128('1'), '1', {}, []], [0, -1, None, 'x']):
        cases.append({'getMore': identifier, 'collection': 'rows', 'batchSize': batch})
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.cursor_envelopes
            db.rows.insert_one({'_id': 1})
            actual = []
            for command in cases:
                result = reply(db, command)
                if result[0] == 'error':
                    actual.append(result)
                else:
                    actual.append((bool(result[1]['id']), len(result[2])))
                    cancel(db, result[1])
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def buffered_rows(addresses, client):
    kinds = KINDS[:-1] + ['find_reverse', 'find_projected']
    cases = list(product(kinds, [OMITTED, 0, 1], ['delete', 'shrink', 'replace']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.cursor_buffered_rows
            actual = []
            for kind, first, mutation in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'rank': i, 'payload': 'x'*(8*1024*1024)} for i in range(3)])
                command = opening(kind, first)
                if kind == 'find_reverse': command['sort'] = {'$natural': -1}
                if kind == 'find_projected':
                    command['filter'] = {'rank': {'$gte': 0}}
                    command['projection'] = {'payload': 1, 'copy': '$rank'}
                opened = reply(db, command)
                if first == 0:
                    opened = reply(db, continuation(opened[1]))
                assert opened[0] == 'ok' and len(opened[2]) == 1, (kind, first, opened[0])
                if mutation == 'delete': db.rows.delete_one({'_id': 1})
                elif mutation == 'shrink': db.rows.update_one({'_id': 1}, {'$set': {'payload': 'changed'}})
                else: db.rows.replace_one({'_id': 1}, {'_id': 1, 'rank': 1, 'replacement': True})
                actual.append(trace(db, continuation(opened[1])))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def cursor_batch_cases(addresses, client):
    total = 0
    for check in [large_counts, typed_batches, byte_batches, cursor_envelopes, buffered_rows]:
        count = check(addresses, client)
        print(f'{check.__name__}: {count} reference comparisons passed', flush=True)
        total += count
    return total
