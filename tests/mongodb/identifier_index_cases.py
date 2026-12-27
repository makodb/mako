"""Ordered identifier traversal, live mutations and source-buffer boundaries."""
from itertools import product
from random import Random
import math
import struct
from bson import BSON, Binary, Decimal128, Int64, ObjectId
from pymongo.errors import BulkWriteError
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation, trace


def command(kind, direction, batch):
    if kind.startswith('find'):
        result = {'find': 'rows', 'sort': {'_id': direction}, 'batchSize': batch}
        if kind == 'find_project': result['projection'] = {'_id': 0, 'copy': '$_id', 'marker': 1}
        return result
    pipeline = [{'$sort': {'_id': direction}}]
    if kind == 'aggregate_project': pipeline.append({'$project': {'_id': 0, 'copy': '$_id', 'marker': 1}})
    if kind == 'aggregate_residual': pipeline.append({'$set': {'copy': '$_id'}})
    return {'aggregate': 'rows', 'pipeline': pipeline, 'cursor': {'batchSize': batch}}


def live_mutations(addresses, client):
    kinds = ['find', 'find_project', 'aggregate', 'aggregate_project', 'aggregate_residual']
    changes = ['insert_between', 'insert_after', 'insert_before', 'delete_middle', 'update_middle', 'replace_consumed']
    cases = list(product(kinds, [1,-1], [0,1,3], [1,2], changes))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_live_cursors
            actual = []
            for kind, direction, batch, more, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'marker': 'old'} for i in [1,3,5]])
                opened = reply(db, command(kind, direction, batch))
                assert opened[0] == 'ok', opened
                _, cursor, rows = opened
                first = (bool(cursor['id']), [BSON.encode(row) for row in rows])
                if change == 'insert_between': db.rows.insert_one({'_id': 2 if direction == 1 else 4, 'marker': 'new'})
                elif change == 'insert_after': db.rows.insert_one({'_id': 6 if direction == 1 else 0, 'marker': 'new'})
                elif change == 'insert_before': db.rows.insert_one({'_id': 0 if direction == 1 else 6, 'marker': 'new'})
                elif change == 'delete_middle': db.rows.delete_one({'_id': 3})
                elif change == 'update_middle': db.rows.update_one({'_id': 3}, {'$set': {'marker': 'new'}})
                else:
                    consumed = 1 if direction == 1 else 5
                    db.rows.delete_one({'_id': consumed})
                    db.rows.insert_one({'_id': consumed, 'marker': 'replacement'})
                following = trace(db, continuation(cursor, more), more) if cursor['id'] else []
                actual.append((first, following))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def numeric_values():
    values=[0,Int64(0),0.0,-0.0,Decimal128('0E-6176'),Decimal128('-0E6111'),-1,1,Int64(-2**63),Int64(2**63-1),
            float(-2**63),float(2**63),Int64(2**53-1),Int64(2**53),Int64(2**53+1),float(2**53),float(2**53+1),
            float('nan'),float('inf'),float('-inf'),float.fromhex('0x0.0000000000001p-1022'),
            -float.fromhex('0x0.0000000000001p-1022'),float.fromhex('0x1.fffffffffffffp+1023')]
    values += [Decimal128(x) for x in ['NaN','-NaN','sNaN','-sNaN','Infinity','-Infinity','1','1.00','1.1','-1.1',
              '1E-6176','-1E-6176','9.999999999999999999999999999999999E6144','9223372036854775807','-9223372036854775808',
              '9007199254740993','0.1000000000000000055511151231257827','0.1000000000000000055511151231257828']]
    values += [0.1,math.nextafter(0.1,0),math.nextafter(0.1,1)]
    rng=Random(2408)
    for i in range(256):
        values.append(struct.unpack('>d',rng.getrandbits(64).to_bytes(8,'big'))[0])
        values.append(Int64(rng.randrange(-2**63,2**63)))
        values.append(Decimal128(('-' if rng.randrange(2) else '')+str(rng.randrange(1,10**34))+'E'+str(rng.randrange(-6176,6112))))
    return values


def mixed_identifier_order(addresses, client):
    values = numeric_values()
    values += [None, False, True, '', '\0', 'a', 'a\0b', 'aa', 'é', {'a': 1}, {'z': 0}, {'a': ''},
               {'a': [1, 2]}, {'a': [1, 2.0]}, {'a': {'x': 1}}, {'b': 1, 'a': 2},
               {'a': 2, 'b': 1}, Binary(b''), Binary(b'abc'), ObjectId('00112233445566778899aabb')]
    cases = list(product(['find', 'find_project', 'aggregate', 'aggregate_project', 'aggregate_residual'], [1,-1], [0,1,101,1000]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_mixed_order
            rows = [{'_id': value, 'marker': i} for i, value in enumerate(values)]
            try:
                result = db.rows.insert_many(rows, ordered=False)
                inserted = (len(result.inserted_ids), [])
            except BulkWriteError as error:
                inserted = (error.details['nInserted'], [(row['index'], row['code']) for row in error.details['writeErrors']])
            actual = [inserted] + [trace(db, command(kind, direction, first), 7) for kind, direction, first in cases]
            compare(actual, expected, ['insert numeric and BSON identifiers']+cases)
            expected = actual
    return len(cases)+1


def large_identifier_plans(addresses, client):
    cases = list(product(['find', 'aggregate'], [1,-1], [0,1,101], [False,True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.identifier_large_plans
            db.rows.insert_many([{'_id': i, 'marker': i, 'payload': 'x'*(6*1024*1024)} for i in range(20)])
            actual = []
            for kind, direction, first, project in cases:
                cmd = command(kind, direction, first)
                cmd['allowDiskUse'] = False
                if project:
                    if kind == 'find': cmd['projection'] = {'payload': 0}
                    else: cmd['pipeline'].append({'$project': {'payload': 0}})
                actual.append(trace(db, cmd))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def source_buffer_boundaries(addresses, client):
    kinds = ['find', 'find_project', 'aggregate', 'aggregate_project', 'aggregate_residual']
    changes = ['update_cached', 'update_after', 'insert_cached', 'insert_after', 'delete_cached', 'delete_after']
    cases = list(product(kinds, [1,-1], [1,31,32,33], changes))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.identifier_source_buffers
            actual = []
            for kind, direction, first, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'marker': 'old'} for i in range(1,41)])
                opened = reply(db, command(kind, direction, first))
                assert opened[0] == 'ok', opened
                target = (16 if direction == 1 else 25) if change.endswith('cached') else (34 if direction == 1 else 7)
                if change.startswith('update'): db.rows.update_one({'_id': target}, {'$set': {'marker': 'new'}})
                elif change.startswith('delete'): db.rows.delete_one({'_id': target})
                else: db.rows.insert_one({'_id': target+0.5*direction, 'marker': 'new'})
                actual.append(trace(db, continuation(opened[1], 7), 7))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def buffered_index_rows(addresses, client):
    cases = list(product(['find', 'aggregate'], [1,-1], [0,101], ['delete','shrink']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=120000) as connection:
            db = connection.identifier_buffered_rows
            actual = []
            for kind, direction, first, change in cases:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'marker': 'old', 'payload': 'x'*(8*1024*1024)} for i in [1,3,5]])
                opened = reply(db, command(kind, direction, first))
                if first == 0: opened = reply(db, continuation(opened[1]))
                assert opened[0] == 'ok' and len(opened[2]) == 1, (kind, direction, first, opened[0])
                if change == 'delete': db.rows.delete_one({'_id': 3})
                else: db.rows.update_one({'_id': 3}, {'$set': {'marker': 'new', 'payload': 'small'}})
                actual.append(trace(db, continuation(opened[1])))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def identifier_index_cases(addresses, client):
    total = 0
    for check in [live_mutations, mixed_identifier_order, source_buffer_boundaries, buffered_index_rows, large_identifier_plans]:
        count = check(addresses, client)
        print(f'{check.__name__}: {count} reference comparisons passed', flush=True)
        total += count
    return total
