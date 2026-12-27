"""Trigonometric numeric types, decimal cohorts and executor contexts."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command

def values():
    return [0,-0.0,1,2,10,100,-1,0.5,Int64(2**63-1),float.fromhex('0x0.0000000000001p-1022'),
            float('inf'),float('-inf'),float('nan'),
            *[Decimal128(s) for s in ['0','-0','1','1.0','2','10','0.5',
                                      '1.000000000000000000000000000000001',
                                      '0.9999999999999999999999999999999999',
                                      '1e-6176','9.999999999999999999999999999999999e6144',
                                      'Infinity','-Infinity','NaN']],
            None,True,'2',[],{},None]

def capture(address, client, rows=None):
    if rows is None:rows=[]
    operands=values();assert len(operands)==33
    with client(address) as connection:
        db=connection.trigonometric_value_probe
        connection.drop_database(db.name)
        for index,operator,mode,first in product(range(33),range(16),['field','literal','group','group_key','facet'],[0,101]):
            document={'_id':0,'zero':0,'flag':True}
            if index!=32:document['v']=operands[index]
            db.samples.replace_one({'_id':0},document,upsert=True)
            value=({'$literal':operands[index]} if index!=32 else '$$REMOVE') if mode=='literal' else '$v'
            expression=([{name:value} for name in ['$acos', '$acosh', '$asin', '$asinh', '$atan', '$atanh', '$cos', '$cosh', '$sin', '$sinh', '$tan', '$tanh', '$degreesToRadians', '$radiansToDegrees']]+[{'$atan2':[value,2]},{'$atan2':[2,value]}])[operator]
            project={'$project':{'_id':0,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$first':expression}}},{'$project':{'_id':0,'r':1}}]
            elif mode=='group_key':pipeline=[{'$group':{'_id':expression}},{'$project':{'_id':0,'r':'$_id'}}]
            elif mode=='facet':pipeline=[{'$facet':{'result':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            case=[index,operator,mode,first]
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


def trigonometric_values(addresses, client):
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
