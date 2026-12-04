"""Cold and warmed foreign projection trials across cursor mutations."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from lookup_foreign_pin_cases import normalized

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_trial_cursor_pins
        for count,warm,action,first in product([31,32,33,65,101,102],[0,2],['insert','drop','delete','update'],[0,1]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':1} for i in range(2)])
            db.foreign.insert_many([{'_id':i,'key':1} for i in range(count)])
            metadata=raw_command(address,db.name,{'listCollections':1,'filter':{'name':'foreign'},'cursor':{}})
            command={'aggregate':'rows','pipeline':[{'$lookup':{'from':'foreign','localField':'key','foreignField':'key','pipeline':[{'$project':{'key':1,'v':{'$add':['$_id',0]}}}],'as':'joined'}},{'$unwind':'$joined'}],'cursor':{'batchSize':first}}
            warm_replies=[]
            for _ in range(warm):
                opening={**command,'cursor':{'batchSize':1000}}
                reply=raw_command(address,db.name,opening);body=BSON(reply.raw).decode()
                assert body['ok'] and not body['cursor']['id']
                warm_replies.append([BSON.encode(opening).hex(),reply.raw.hex()])
            row={'case':[count,warm,action,first],'warm_replies':warm_replies,'collection_metadata_reply':metadata.raw.hex(),'requests':[],'replies':[],'trace':[]};rows.append(row)
            for step in range(260):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    row['trace'].append(['error',body]);break
                cursor=body['cursor'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in documents]])
                if step==0:
                    if action=='insert':db.foreign.insert_one({'_id':1000,'key':1})
                    elif action=='drop':db.foreign.drop()
                    elif action=='delete':db.foreign.delete_one({'_id':count-1})
                    elif action=='update':db.foreign.update_one({'_id':count-1},{'$set':{'key':2}})
                if not cursor['id']:break
                command={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def observe(rows,reference):pass

def lookup_trial_cursor_pins(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
