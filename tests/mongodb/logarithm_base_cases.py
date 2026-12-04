"""Logarithm binary operands, numeric conversion and validation order."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command

def values():
    return [None,None,True,'x',[],{},0,-0.0,-1,1,2,0.5,
            float('nan'),float('inf'),float('-inf'),Int64(2**63-1),
            *[Decimal128(s) for s in ['0','-1','1','2','0.5','NaN','Infinity','1e-6176','9.999999999999999999999999999999999e6144']],
            1.0000000000000002,0.9999999999999999,0.1,Decimal128('0.1'),
            Decimal128('1.000000000000000000000000000000001')]

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==30
    with client(address) as connection:
        db=connection.logarithm_base_probe
        connection.drop_database(db.name)
        for left,right,mode,first in product(range(30),range(30),['field','literal','group'],[0,101]):
            document={'_id':0}
            if left!=1:document['v']=operands[left]
            if right!=1:document['b']=operands[right]
            db.samples.replace_one({'_id':0},document,upsert=True)
            args=['$v','$b']
            if mode=='literal':args=[{'$literal':operands[i]} if i!=1 else '$$REMOVE' for i in [left,right]]
            expression={'$log':args}
            pipeline=[{'$project':{'_id':0,'r':expression}}]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[left,right,mode,first]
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


def logarithm_bases(addresses, client):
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
