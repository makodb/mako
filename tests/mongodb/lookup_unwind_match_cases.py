"""Filter absorption after lookup/unwind and its effect on foreign errors."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_unwind_matches
        connection.drop_database(db.name)
        db.rows.insert_many([{'_id':i,'key':1} for i in range(2)])
        for bad in [None,0,1,2]:
            db['f'+str(bad)].insert_many([{'_id':i,'key':1,'den':0 if i==bad else 1} for i in range(4)])
        filters={'all':{},'id0':{'joined._id':0},'id2':{'joined._id':2},'den1':{'joined.den':1},'split':{'_id':0,'joined._id':2}}
        for bad,mode,kind,limit,first in product([None,0,1,2],['plain','index','preserve'],filters,[False,True],[0,1,101]):
            spec={'from':'f'+str(bad),'localField':'key','foreignField':'key','as':'joined','pipeline':[{'$set':{'value':{'$divide':[1,'$den']}}}]}
            unwind={'path':'$joined'}
            if mode=='index':unwind['includeArrayIndex']='position'
            if mode=='preserve':unwind['preserveNullAndEmptyArrays']=True
            pipeline=[{'$lookup':spec},{'$unwind':unwind},{'$match':filters[kind]}]
            if limit:pipeline.append({'$limit':1})
            command={'aggregate':'rows','pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':[bad,mode,kind,limit,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(15):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                    row['trace'].append([bool(cursor_id),[BSON.encode(document).hex() for document in documents]])
                    if not cursor_id:break
                command={'getMore':cursor_id,'collection':'rows','batchSize':max(first,1)}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def lookup_unwind_matches(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
