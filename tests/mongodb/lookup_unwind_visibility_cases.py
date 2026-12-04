"""Foreign cursor restore at buffered source boundaries in lookup/unwind."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from lookup_foreign_pin_cases import normalized

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_unwind_pins
        for count,indexed,action,first in product([65],[False,True],['update','delete'],[1]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':1} for i in range(2)])
            db.foreign.insert_many([{'_id':i,'key':1} for i in range(count)])
            if indexed:db.foreign.create_index('key',name='join_key')
            metadata=raw_command(address,db.name,{'listCollections':1,'filter':{'name':'foreign'},'cursor':{}})
            command={'aggregate':'rows','pipeline':[{'$lookup':{'from':'foreign','localField':'key','foreignField':'key','as':'joined'}},{'$unwind':'$joined'}],'cursor':{'batchSize':first}}
            row={'case':[count,indexed,action,first],'collection_metadata_reply':metadata.raw.hex(),'requests':[],'replies':[],'trace':[]};rows.append(row)
            for step in range(140):
                row['requests'].append(BSON.encode(command).hex())
                reply=raw_command(address,db.name,command);row['replies'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                if not body['ok']:
                    row['trace'].append(['error',body]);break
                cursor=body['cursor'];documents=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in documents]])
                if step==0:
                    if action=='insert':db.foreign.insert_one({'_id':1000,'key':1})
                    elif action=='update':db.foreign.update_one({'_id':50},{'$set':{'changed':True}})
                    elif action=='delete':db.foreign.delete_one({'_id':50})
                    elif action=='drop':db.foreign.drop()
                    elif indexed:db.foreign.drop_index('join_key')
                if not cursor['id']:break
                command={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def observe(rows,reference):pass

def lookup_unwind_visibility(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
