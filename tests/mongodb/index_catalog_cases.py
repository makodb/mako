"""Index catalog snapshots, namespace/UUID lookup and ordered option validation."""
from itertools import product
import struct
from bson import BSON, Binary, Decimal128, Int64, Regex
from aggregate_cases import compare, reply
from catalog_cases import uuid_for
from cursor_batch_cases import continuation
from cursor_resource_cases import wire_database
from predicate_cases import raw_document


def capture(db, command):
    result = reply(db, command)
    batches = []
    while result[0] != 'error':
        _, cursor, rows = result
        batches.append((cursor['ns'], bool(cursor['id']), [BSON.encode(row) for row in rows]))
        if not cursor['id']: break
        result = reply(db, continuation(cursor, 1))
    if result[0] == 'error': batches.append(result)
    return batches


def catalog_options(addresses, client):
    flags = [None, False, True, 0, 1, -1, -0.0, 0.5, float('nan'), float('inf'),
             Decimal128('0'), Decimal128('-0'), Decimal128('1E-6176'),
             Decimal128('NaN'), Decimal128('sNaN'), Decimal128('Infinity'), '', [], {}, Binary(b'1')]
    targets = ['rows', 'empty', 'missing', '', '.', '.a', 'a.b', 'a.', 'a\0b', '$cmd',
               'a$b', 'system.foo', 'x'*300, 1, None, {}, [], Binary(b'x'*16, 0),
               Binary(b'x'*16, 3)] + [Binary(b'x'*size, 4) for size in [0, 4, 15, 16, 17, 32]]
    cases = [{'listIndexes': t} for t in targets]
    for field, value, strict in product(['includeBuildUUIDs', 'includeIndexBuildInfo'], flags, [False, True]):
        cases.append({'listIndexes': 'rows', field: value, 'apiVersion': '1', 'apiStrict': strict})
    for a, b in product([None, False, True, 0, 1], repeat=2):
        cases.append({'listIndexes': 'rows', 'includeBuildUUIDs': a, 'includeIndexBuildInfo': b})
    sizes = [None, False, True, -1, -0.5, 0, 0.5, 1, 1.5, Int64(2**63-1),
             float(2**63), float('nan'), float('inf'), '', {}, [], Decimal128('1.5'),
             Decimal128('NaN'), Decimal128('1E-6176')]
    options = [{}, {'cursor': None}, {'cursor': {}}, {'cursor': 1}, {'cursor': []}]
    options += [{'cursor': {'batchSize': n}} for n in sizes]
    options += [{'includeBuildUUIDs': True, 'includeIndexBuildInfo': True},
                {'includeBuildUUIDs': 'bad'}, {'cursor': {'unknown': 1}}, {'unknown': 1},
                {'apiVersion': '1', 'apiStrict': True, 'includeBuildUUIDs': False},
                {'comment': {'a': [1, 2]}}, {'comment': Regex('x')}, {'maxTimeMS': 0}]
    options += [{'readConcern': value} for value in [None, 0, {}, {'level': None}, {'level': 'local'},
                {'level': 'majority'}, {'level': 'available'}, {'level': 'linearizable'},
                {'level': 'snapshot'}, {'level': 'bad'}, {'x': 1}]]
    options += [{'writeConcern': value} for value in [None, 0, {}, {'w': 1}]]
    cases += [{'listIndexes': t, **o} for t, o in product(targets, options)]
    conflicts = [{'cursor': 1}, {'cursor': {'batchSize': -1}}, {'cursor': {'unknown': 1}},
                 {'includeBuildUUIDs': 'bad'}, {'includeIndexBuildInfo': []}, {'unknown': 1},
                 {'apiVersion': '1', 'apiStrict': True, 'includeBuildUUIDs': False},
                 {'includeBuildUUIDs': True, 'includeIndexBuildInfo': True},
                 {'readConcern': 1}, {'readConcern': {'level': 'bad'}}]
    cases += [{'listIndexes': t, **a, **b} for t, a, b in product(['rows', '', 'missing'], conflicts, conflicts)]
    expected = None
    for address in reversed(addresses):
        with client(address) as conn:
            db = conn.index_catalog_options
            db.rows.insert_one({'_id': 1})
            db.create_collection('empty')
            actual = [capture(db, cmd) for cmd in cases]
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def catalog_lifetimes(addresses, client):
    expected = None
    cases = list(product(['name', 'uuid'], [False, True], ['drop', 'rename', 'cross', 'database', 'replace', 'insert']))
    for address in reversed(addresses):
        with client(address) as conn:
            results, labels = [], []
            for i, (target, info, action) in enumerate(cases):
                db = conn[f'index_catalog_life_{i}']
                db.create_collection('rows')
                uuid = uuid_for(db, 'rows')
                key = uuid if target == 'uuid' else 'rows'
                command = {'listIndexes': key, 'cursor': {'batchSize': 0}, 'includeIndexBuildInfo': info}
                cursor = db.command(command)['cursor']
                assert cursor['ns'] == f'{db.name}.rows' and cursor['firstBatch'] == [] and cursor['id']
                if action == 'drop': db.rows.drop()
                if action == 'rename': db.rows.rename('renamed')
                if action == 'cross':
                    conn.admin.command({'renameCollection': f'{db.name}.rows', 'to': f'{db.name}_other.moved'})
                if action == 'database': conn.drop_database(db.name)
                if action == 'replace':
                    db.rows.drop(); db.create_collection('rows')
                if action == 'insert': db.rows.insert_one({'_id': 1})
                results.append(capture(db, continuation(cursor, 1))); labels.append((i, 'snapshot'))
                results.append(capture(db, {'listIndexes': uuid})); labels.append((i, 'uuid'))
                # UUIDs are scoped to the requested database.
                results.append(capture(conn[f'{db.name}_other'], {'listIndexes': uuid})); labels.append((i, 'wrong database'))
                if action == 'cross':
                    other = conn[f'{db.name}_other']
                    results.append(capture(other, {'listIndexes': uuid_for(other, 'moved')})); labels.append((i, 'new uuid'))
                if action == 'rename':
                    db.renamed.rename('rows')
                    results.append(capture(db, {'listIndexes': uuid})); labels.append((i, 'rename back'))
            compare(results, expected, labels)
            expected = results
            helper = conn.index_catalog_helpers
            helper.create_collection('empty')
            assert list(helper.empty.list_indexes()) == [{'v': 2, 'key': {'_id': 1}, 'name': '_id_'}]
            assert helper.empty.index_information() == {'_id_': {'v': 2, 'key': [('_id', 1)]}}
            cursor = helper.command({'listIndexes': 'empty', 'cursor': {'batchSize': 0}})['cursor']
            wrong = reply(helper, {'getMore': cursor['id'], 'collection': 'wrong'})
            assert wrong == ('error', 13, 'Unauthorized'), wrong
            helper.command({'killCursors': 'empty', 'cursors': [cursor['id']]})
            assert reply(helper, continuation(cursor)) == ('error', 43, 'CursorNotFound')
    return len(cases) + 3


def catalog_raw_options(addresses, client):
    cases = []
    start = BSON.encode({'listIndexes': 'rows'})[4:-1]
    for field, (tag, payload), strict in product(
            ['includeBuildUUIDs', 'includeIndexBuildInfo', 'cursor', 'listIndexes'],
            [(6, b''), (14, struct.pack('<i', 5)+b'rows\0')], [False, True]):
        element = bytes([tag]) + field.encode() + b'\0' + payload
        suffix = BSON.encode({'apiVersion': '1', 'apiStrict': strict})[4:-1]
        cases.append(raw_document((b'' if field == 'listIndexes' else start) + element + suffix))
    undefined_batch = raw_document(b'\x06batchSize\0')
    cases.append(raw_document(start+b'\x03cursor\0'+undefined_batch.raw))
    undefined_level = raw_document(b'\x06level\0')
    cases.append(raw_document(start+b'\x03readConcern\0'+undefined_level.raw))
    expected = None
    for address in reversed(addresses):
        with client(address) as conn:
            db = conn.index_catalog_raw
            db.create_collection('rows')
            with wire_database(address, db.name) as wire:
                actual = [capture(wire, command) for command in cases]
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def cursor_namespaces(addresses, client):
    openings = [{'find': 'rows', 'batchSize': 0},
                {'aggregate': 'rows', 'pipeline': [], 'cursor': {'batchSize': 0}},
                {'listCollections': 1, 'nameOnly': True, 'cursor': {'batchSize': 0}},
                {'listIndexes': 'rows', 'cursor': {'batchSize': 0}}]
    cases = list(product(openings, [(False, True), (True, False), (True, True)]))
    expected = None
    for address in reversed(addresses):
        with client(address) as conn:
            db = conn.index_catalog_cursor_namespaces
            db.rows.insert_one({'_id': 1})
            actual = []
            for opening, (wrongdb, wrongcoll) in cases:
                cursor = db.command(opening)['cursor']
                command = continuation(cursor)
                if wrongcoll: command['collection'] = 'wrong'
                wrong = reply(conn.index_catalog_wrong if wrongdb else db, command)
                assert wrong == ('error', 13, 'Unauthorized'), wrong
                actual.append(capture(db, continuation(cursor)))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def index_catalog_cases(addresses, client):
    total = 0
    for run in [catalog_options, catalog_lifetimes, catalog_raw_options, cursor_namespaces]:
        count = run(addresses, client)
        print(f'{run.__name__}: {count} reference comparisons/scenarios passed', flush=True)
        total += count
    return total
