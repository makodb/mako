"""Foreign row consumption and delayed failures for adjacent lookup/unwind."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_unwind_stream
        connection.drop_database(db.name)
        db.rows.insert_many([{'_id':0,'key':1},{'_id':1,'key':1}])
        sources=[]
        for bad in [None,0,1,2,31,32,33,39]:
            name='f'+str(bad)
            db[name].insert_many([{'_id':i,'key':1,'den':0 if i==bad else 1} for i in range(40)])
            sources.append((bad,name))
        tails={'output':[], 'limit1':[{'$limit':1}], 'limit2':[{'$limit':2}], 'count':[{'$count':'n'}]}
        for (bad,foreign),tail,first in product(sources,tails,[0,1,2,101]):
            spec={'from':foreign,'localField':'key','foreignField':'key','pipeline':[{'$set':{'value':{'$divide':[1,'$den']}}}],'as':'joined'}
            command={'aggregate':'rows','pipeline':[{'$lookup':spec},{'$unwind':{'path':'$joined','includeArrayIndex':'position'}},*tails[tail]],'cursor':{'batchSize':first}}
            row={'case':[bad,tail,first],'requests':[],'replies':[],'trace':[]};rows.append(row);cursor_id=None
            for step in range(90):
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

def lookup_unwind_stream(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
