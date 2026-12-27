"""Partial sort candidate memory, disk policy and retained cursor batches."""
from hashlib import sha256
from itertools import product
from bson import BSON
from pymongo.errors import OperationFailure
from automatic_sort_cases import opening
from write_reply_cases import summarize

PAYLOAD_SIZE=1024*1024

def scenarios():return product(['find','aggregate'],[1,-1],[0,1],[0,2],[False,True])

def drain(db,command,after_open=None):
    result=[]
    for _ in range(140):
        try:reply=db.command(command)
        except OperationFailure as error:
            result.append({'error':summarize(error.details)});return result
        cursor=reply['cursor'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
        digest=sha256()
        for document in documents:digest.update(BSON.encode(document))
        result.append({'ids':[d['_id'] for d in documents],'bytes_sha256':digest.hexdigest(),'open':bool(cursor['id'])})
        if not cursor['id']:return result
        if after_open is not None:after_open();after_open=None
        command={'getMore':cursor['id'],'collection':'rows','batchSize':1000}
    raise AssertionError('cursor did not close')

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address,socketTimeoutMS=600000) as connection:
        db=connection.index_partial_plan_resource_probe
        payload='x'*PAYLOAD_SIZE
        for kind,direction,batch,warm_count,allow_disk in scenarios():
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'k':[i,i+1000],'m':1,'payload':payload} for i in range(128)])
            spec={'key':{'k':1},'name':'candidate','partialFilterExpression':{'m':1}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'k':{'$gte':0,'$lte':1002},'m':1}
            warm=opening(kind,query,{'k':direction},{'_id':1,'payload':1},1000)
            warm['allowDiskUse']=allow_disk
            for _ in range(warm_count):
                warmed=drain(db,warm)
                assert sum(len(r.get('ids',[])) for r in warmed)==128,warmed
            command=opening(kind,query,{'k':direction},{'_id':1,'payload':1},batch)
            command['allowDiskUse']=allow_disk
            observed=drain(db,command,lambda:db.rows.update_many({}, {'$set':{'payload':'after'}}))
            rows.append({'case':[kind,direction,batch,warm_count,allow_disk],
                         'seed':{'count':128,'payload_bytes':PAYLOAD_SIZE,'payload_sha256':sha256(payload.encode()).hexdigest()},
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'warm':BSON.encode(warm).hex(),'trace':observed})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_plan_resources(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
