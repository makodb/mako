"""Bucket stage operands, boundaries, defaults, accumulators and cursor phases."""
from itertools import product
from bson import BSON, Int64, Decimal128, ObjectId, Timestamp, Binary, Regex, MinKey, MaxKey
from datetime import datetime
from bulk_write_cases import raw_command


def specifications():
    pairs=[[-1.0,1.0], [Int64(-1),Int64(1)], [Decimal128('-1.0'),Decimal128('1.0')],
           [float('-inf'),float('inf')], [float('nan'),0], ['a','z'],
           [False,True], [datetime(2020,1,1),datetime(2021,1,1)],
           [Timestamp(1,0),Timestamp(2,0)], [ObjectId('0'*24),ObjectId('f'*24)],
           [Binary(b'a'),Binary(b'z')], [Regex('a'),Regex('z')],
           [[0],[1]], [{'x':0},{'x':1}], [None,None], [MinKey(),MinKey()],
           [MaxKey(),MaxKey()], ['$$REMOVE',None]]
    base={'groupBy':'$v','default':'other'}
    specs=[{**base,'boundaries':p} for pair in pairs for p in [pair,list(reversed(pair))]]
    specs += [{'groupBy':'$v','boundaries':[0,10],'default':v} for v in ['$$REMOVE',{'$literal':None},{'$literal':'$missing'}]]
    return specs


def capture(address,client,rows=None):
    if rows is None:rows=[]
    operands=specifications()
    with client(address) as connection:
        db=connection.bucket_value_probe;connection.drop_database(db.name);db.create_collection('empty')
        db.rows.insert_many([{'_id':i,'v':v} for i,v in enumerate([0,1,4,5,7,9])])
        db.mixed.insert_many([{'_id':i,'v':v} for i,v in enumerate([-1,0,1,9,10,11,None,'x'])]+[{'_id':99}])
        for collection,index,first in product(['empty','rows'],range(len(operands)),[0,101]):
            command={'aggregate':collection,'pipeline':[{'$bucket':operands[index]}],'cursor':{'batchSize':first},'let':{'lo':0}}
            row={'case':[collection,index,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for _ in range(20):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id']
                    assert cursor['ns']==db.name+'.'+collection
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def bucket_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
