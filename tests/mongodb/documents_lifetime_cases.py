"""Collectionless document cursors across catalog and foreign data changes."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    actions=['none','insert','update','delete','drop_foreign','rename_foreign','drop_database','kill']
    with client(address) as connection:
        db=connection.documents_lifetime_probe
        for kind,first,action in product(['plain','sort','group','lookup'],[0,1,2],actions):
            connection.drop_database(db.name)
            db.foreign.insert_many([{'_id':i,'k':i,'v':i} for i in range(4)])
            pipeline=[{'$documents':[{'_id':i,'k':i} for i in range(4)]}]
            if kind=='sort':pipeline.append({'$sort':{'_id':-1}})
            elif kind=='group':pipeline.append({'$group':{'_id':None,'n':{'$sum':1}}})
            elif kind=='lookup':pipeline.append({'$lookup':{'from':'foreign','localField':'k','foreignField':'k','pipeline':[{'$sort':{'_id':1}}],'as':'joined'}})
            command={'aggregate':1,'pipeline':pipeline,'cursor':{'batchSize':first}}
            row={'case':[kind,first,action],'requests':[],'replies':[],'trace':[]};rows.append(row)
            cursor_id=None;cursor_collection=None
            for step in range(20):
                row['requests'].append(BSON.encode(command).hex());reply=raw_command(address,db.name,command)
                row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code']==43:
                        assert cursor_id is not None and body['errmsg']==f'cursor id {cursor_id} not found'
                        body['errmsg']='cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error',body])
                    if cursor_id is None or body['code']==43:break
                else:
                    cursor=body['cursor'];cursor_id=cursor['id'];assert cursor['ns'].startswith(db.name+'.')
                    cursor_collection=cursor['ns'][len(db.name)+1:]
                    row['trace'].append([bool(cursor_id),cursor['ns'],[BSON.encode(d).hex() for d in cursor.get('firstBatch',cursor.get('nextBatch'))]])
                    if not cursor_id:break
                if step==0:
                    if action=='insert':db.foreign.insert_one({'_id':99,'k':2,'v':99})
                    elif action=='update':assert db.foreign.update_many({}, {'$set':{'v':9}}).matched_count==4
                    elif action=='delete':assert db.foreign.delete_many({}).deleted_count==4
                    elif action=='drop_foreign':db.foreign.drop()
                    elif action=='rename_foreign':db.foreign.rename('renamed')
                    elif action=='drop_database':connection.drop_database(db.name)
                    elif action=='kill':
                        killed=db.command({'killCursors':cursor_collection,'cursors':[cursor_id]})
                        assert killed['cursorsKilled']==[cursor_id] and not killed['cursorsNotFound']
                command={'getMore':cursor_id,'collection':cursor_collection,'batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]
def observe(rows,reference):pass

def documents_lifetimes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
