"""Constant query predicate validation and execution across read APIs."""
from itertools import product
from bson import BSON,Decimal128,Int64
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    values=[None,False,True,0,1,2,-1,.5,1.,1.5,float('nan'),float('inf'),
            Int64(1),Decimal128('1'),Decimal128('1.5'),'1','',[],{},[1]]
    with client(address) as connection:
        db=connection.query_constant_probe;connection.drop_database(db.name)
        db.rows.insert_many([{'_id':0,'n':1},{'_id':1,'n':2}])
        for operator,index,api,nested in product(['$alwaysFalse','$alwaysTrue'],range(len(values)),
                ['find','aggregate','count','distinct'],[False,True]):
            query={operator:values[index]}
            if nested:query={'$and':[{'n':{'$gt':0}},query]}
            command={
                'find':{'find':'rows','filter':query,'batchSize':101},
                'aggregate':{'aggregate':'rows','pipeline':[{'$match':query}],'cursor':{'batchSize':101}},
                'count':{'count':'rows','query':query},
                'distinct':{'distinct':'rows','key':'n','query':query},
            }[api]
            reply=raw_command(address,db.name,command)
            decoded=BSON(reply.raw).decode()
            if decoded.get('ok') and 'cursor' in decoded:assert decoded['cursor']['id']==0
            rows.append({'case':[operator,index,api,nested],'request':BSON.encode(command).hex(),
                         'reply':reply.raw.hex(),'decoded':decoded})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    results=[]
    for row in rows:
        body=BSON(bytes.fromhex(row['reply'])).decode()
        if body.get('ok') and 'cursor' in body:
            assert set(body)=={'ok','cursor'}
            cursor=body['cursor'];assert set(cursor)=={'id','ns','firstBatch'} and cursor['id']==0
            # Command and cursor envelopes have no field-order contract. Keep
            # BSON types and the exact order of fields inside result documents.
            header=BSON.encode({'ok':body['ok'],'id':cursor['id'],'ns':cursor['ns']}).hex()
            results.append(['cursor',header,[BSON.encode(document).hex() for document in cursor['firstBatch']]])
        else:results.append(row['reply'])
    return results
def observe(rows,reference):pass

def query_constants(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
