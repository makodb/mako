"""Exact classic BSON and native reply boundaries, including error cursors."""
from itertools import product
import hashlib
from bson import BSON
from bulk_write_cases import raw_command

SIZES=[16793599,16793600,16793601,16809871,16809872,16809873]

def observe_frame(raw,reference,name):pass
def observe(rows,reference):pass

def capture(address,client,rows=None,reference=False):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_resources;connection.drop_database(db.name)
        for size in SIZES:
            foreign=[{'_id':i,'key':1,'payload':'x'*(1024*1024)} for i in range(16)]
            base=len(BSON.encode({'_id':0,'key':1,'joined':foreign}));assert base==16777898,base
            foreign[0]['payload']+='x'*(size-base)
            assert len(BSON.encode({'_id':0,'key':1,'joined':foreign}))==size
            db[f'f{size}'].insert_many(foreign)
        for size,mode,count,first in product(SIZES,['basic','pipeline'],[1,2],[0,1]):
            db.rows.drop();db.rows.insert_many([{'_id':i,'key':1} for i in range(count)])
            spec={'from':f'f{size}','localField':'key','foreignField':'key','as':'joined'}
            if mode=='pipeline':spec['pipeline']=[]
            command={'aggregate':'rows','pipeline':[{'$lookup':spec}],'cursor':{'batchSize':first}}
            row={'case':[size,mode,count,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(8):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);name=f'{len(rows)-1:03d}-{step}.bson';observe_frame(reply.raw,reference,name)
                row['replies'].append({'frame':name,'sha256':hashlib.sha256(reply.raw).hexdigest(),'bytes':len(reply.raw)})
                decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    if decoded['code']==43:
                        assert cursor_id is not None and decoded['errmsg']==f'cursor id {cursor_id} not found'
                        decoded['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',decoded])
                    if cursor_id is None or decoded['code']==43:break
                else:
                    cursor=decoded['cursor'];cursor_id=cursor['id'];batch=cursor.get('firstBatch',cursor.get('nextBatch'));documents=[]
                    for document in batch:
                        data=BSON.encode(document);assert len(data)==size,(row['case'],len(data));documents.append({'sha256':hashlib.sha256(data).hexdigest(),'bytes':len(data)})
                    row['trace'].append([bool(cursor_id),cursor['ns'],documents])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def lookup_output_boundaries(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client,reference=expected is None);observe(rows,expected is None);traces=[row['trace'] for row in rows]
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
