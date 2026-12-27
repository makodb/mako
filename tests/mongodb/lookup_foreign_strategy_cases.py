"""Foreign mutations across hash, nested-loop and indexed lookup cursors."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from lookup_foreign_pin_cases import normalized

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_foreign_strategy
        shapes=[('plain',[]),('project_after',[{'$project':{'_id':1,'joined':1}}]),('count_after',[{'$count':'n'}]),('limit_after',[{'$limit':3}])]
        for (shape,suffix),strategy,action,size in product(shapes,['hash','nested','indexed'],['insert','update','delete','drop','recreate','drop_index'],[0,1,3,40]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':i%3} for i in range(40)])
            db.foreign.insert_many([{'_id':10+i,'key':i%3,'version':0} for i in range(6)])
            if strategy=='indexed':db.foreign.create_index('key',name='join_key')
            metadata=raw_command(address,db.name,{'listCollections':1,'filter':{'name':'foreign'},'cursor':{}})
            command={'aggregate':'rows','pipeline':[{'$lookup':{'from':'foreign','localField':'key','foreignField':'key','as':'joined'}},*suffix],'allowDiskUse':strategy!='nested','cursor':{'batchSize':size}}
            row={'case':[shape,strategy,action,size],'collection_metadata_reply':metadata.raw.hex(),'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
            current=command
            for step in range(96):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                if step==0:
                    if action=='insert':db.foreign.insert_one({'_id':20,'key':1,'version':1})
                    elif action=='update':db.foreign.update_many({}, {'$set':{'key':1,'version':1}})
                    elif action=='delete':db.foreign.delete_many({})
                    elif action in ['drop','recreate']:
                        db.foreign.drop()
                        if action=='recreate':db.foreign.insert_one({'_id':20,'key':1,'version':1})
                    elif strategy=='indexed':db.foreign.drop_index('join_key')
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def observe(rows,reference):pass

def lookup_foreign_strategies(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
