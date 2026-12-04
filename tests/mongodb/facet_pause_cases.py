"""Facet tee pauses, branch error order and early upstream disposal."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address, client, rows=None):
    if rows is None: rows=[]
    with client(address) as connection:
        db=connection.facet_pause_probe;connection.drop_database(db.name)
        documents=[{'_id':f'{i:04d}','pad':'x'*(256*1024),'a':1,'b':1} for i in range(402)]
        for start in range(0,len(documents),20):db.samples.insert_many(documents[start:start+20])
        actual_ids=[row['_id'] for row in db.samples.find({}, {'_id':1}).sort('$natural',1)]
        assert actual_ids==[document['_id'] for document in documents]
        cases=[('branches',a,b,order,first) for a,b,order,first in product([0,399,401],[0,399,401],[0,1],[0,101])]
        cases += [('early',a,None,0,first) for a,first in product([0,399,401],[0,101])]
        previous_a=previous_b=None
        for kind,a,b,order,first in cases:
            if previous_a is not None:db.samples.update_one({'_id':f'{previous_a:04d}'},{'$set':{'a':1}})
            if previous_b is not None:db.samples.update_one({'_id':f'{previous_b:04d}'},{'$set':{'b':1}})
            db.samples.update_one({'_id':f'{a:04d}'},{'$set':{'a':0}})
            if b is not None:db.samples.update_one({'_id':f'{b:04d}'},{'$set':{'b':-1}})
            previous_a,previous_b=a,b
            if kind=='branches':
                branches=[('a',[{'$project':{'_id':0,'size':{'$strLenBytes':'$pad'},'v':{'$divide':[1,'$a']}}}]),
                          ('b',[{'$project':{'_id':0,'size':{'$strLenBytes':'$pad'},'v':{'$sqrt':'$b'}}}])]
                if order:branches.reverse()
                pipeline=[{'$facet':dict(branches)}]
            else:
                branch=[{'$limit':1},{'$project':{'_id':0,'size':{'$strLenBytes':'$pad'}}}]
                pipeline=[{'$project':{'pad':1,'v':{'$divide':[1,'$a']}}},{'$facet':{'a':branch,'b':branch}}]
            command={'aggregate':'samples','pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':[kind,a,b,order,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for _ in range(10):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];assert cursor['ns']==db.name+'.samples'
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'samples','batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows


def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def facet_pause(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
