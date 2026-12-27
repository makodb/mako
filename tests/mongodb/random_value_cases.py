"""Random expression types, per-evaluation sampling and variable reuse."""
from itertools import product
import math
from bson import BSON
from bulk_write_cases import raw_command

def observe(rows,reference):
    pass

def scenarios():
    yield from product(['field','projection','group','facet','map','let','reduce'],[0,1,32],[0,1,101])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.random_value_probe;connection.drop_database(db.name);db.create_collection('samples')
        for mode,count,first in scenarios():
            db.samples.delete_many({})
            if count:db.samples.insert_many([{'_id':i} for i in range(count)])
            expression={'$rand':{}}
            if mode=='map':expression={'$map':{'input':{'$range':[0,32]},'in':{'$rand':{}}}}
            elif mode=='let':expression={'$let':{'vars':{'r':{'$rand':{}}},'in':['$$r','$$r']}}
            elif mode=='reduce':expression={'$reduce':{'input':{'$range':[0,16]},'initialValue':[],'in':{'$concatArrays':['$$value',[{'$rand':{}}]]}}}
            project={'$project':{'_id':1,'r':expression}}
            pipeline=[project]
            if mode=='group':pipeline=[{'$group':{'_id':None,'r':{'$push':expression}}}]
            elif mode=='facet':pipeline=[{'$facet':{'r':[project]}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            if mode=='projection':command={'find':'samples','filter':{},'projection':project['$project'],'batchSize':first}
            row={'case':[mode,count,first],'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None
            for _ in range(256):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];collection=cursor['ns'].split('.',1)[1]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':collection,'batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    result=[]
    for row in rows:
        samples=[];trace=[];mode=row['case'][0]
        def normalize(value):
            if isinstance(value,dict):return {key:normalize(child) if key=='r' else child for key,child in value.items()}
            if isinstance(value,list):return [normalize(child) for child in value]
            assert type(value) is float and math.isfinite(value) and 0<=value<1,('invalid sample',row['case'],value)
            samples.append(value);return '<random-double>'
        for part in row['trace']:
            if part[0]=='error':trace.append(part);continue
            documents=[]
            for raw in part[2]:
                document=BSON(bytes.fromhex(raw)).decode()
                if mode=='let':assert len(document['r'])==2 and document['r'][0]==document['r'][1],('variable not reused',row['case'])
                documents.append(BSON.encode(normalize(document)).hex())
            trace.append([part[0],part[1],documents])
        if len(samples)>=16:assert len(set(samples))>1,('random expression reused across evaluations',row['case'])
        result.append(trace)
    return result

def random_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
