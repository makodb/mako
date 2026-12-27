"""Replacement document diagnostics across source modes and BSON types."""
from datetime import datetime, timezone
from itertools import product
from bson import BSON, Binary, ObjectId
from bulk_write_cases import raw_command

def capture(address, client, rows=None):
    if rows is None: rows=[]
    values=[0,None,[],'text',False,1.5,datetime(2020,1,2,tzinfo=timezone.utc),
            ObjectId('0123456789abcdef01234567'),Binary(b'abc'),{'out':1},None,[{'a':1}]]
    with client(address) as connection:
        db=connection.replace_diagnostic_probe
        connection.drop_database(db.name)
        db.outer.insert_one({'_id':0})
        for index,alias,source,first in product(range(12),['$replaceWith','$replaceRoot'],
                                              ['collection','documents','lookup','facet'],[0,101]):
            document={'_id':0,'marker':'kept only when needed'}
            if index!=10:document['v']=values[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            stage={alias:'$v' if alias=='$replaceWith' else {'newRoot':'$v'}}
            collection='samples';pipeline=[stage]
            if source=='documents':
                collection=1;pipeline=[{'$documents':[document]},stage]
            elif source=='lookup':
                collection='outer';pipeline=[{'$lookup':{'from':'samples','pipeline':[stage],'as':'joined'}}]
            elif source=='facet':pipeline=[{'$facet':{'out':[stage]}}]
            command={'aggregate':collection,'pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,alias,source,first]
            row = {'case': case, 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            cursor_id = None
            cursor_collection = None
            for _ in range(30):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    if cursor_id is None or body['code'] == 43:
                        break
                else:
                    cursor = body['cursor']
                    cursor_id = cursor['id']
                    assert cursor['ns'].startswith(db.name + '.')
                    cursor_collection = cursor['ns'][len(db.name) + 1:]
                    row['trace'].append([bool(cursor_id), cursor['ns'],
                                         [BSON.encode(d).hex() for d in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                    if not cursor_id:
                        break
                command = {'getMore': cursor_id, 'collection': cursor_collection,
                           'batchSize': max(first, 1)}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]


def observe(rows, reference):
    pass


def replace_diagnostics(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
