from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def shapes():
    yield 'plain',[],[]
    yield 'sort_before',[{'$sort':{'_id':1}}],[]
    yield 'group_before',[{'$group':{'_id':'$key','key':{'$first':'$key'}}},{'$sort':{'_id':1}}],[]
    yield 'set_before',[{'$set':{'x':1}}],[]
    yield 'project_before',[{'$project':{'_id':1,'key':1}}],[]
    yield 'unwind_before',[{'$unwind':'$values'}],[]
    yield 'sort_after',[],[{'$sort':{'_id':1}}]
    yield 'group_after',[],[{'$group':{'_id':'$key','n':{'$sum':{'$size':'$joined'}}}},{'$sort':{'_id':1}}]
    yield 'count_after',[],[{'$count':'n'}]
    yield 'limit_before',[{'$limit':2}],[]
    yield 'limit_after',[],[{'$limit':2}]
    yield 'unwind_after',[],[{'$unwind':'$joined'}]
    yield 'unwind_limit_after',[],[{'$unwind':'$joined'},{'$limit':1}]
    yield 'project_after',[],[{'$project':{'_id':1,'joined':1}}]

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_pins
        for (name,prefix,suffix),indexed,action,size in product(shapes(),[False,True],['insert','drop','recreate','drop_index'],[0,1,3]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':i%3,'values':[0,1]} for i in range(6)])
            db.foreign.insert_many([{'_id':10+i,'key':i%3} for i in range(6)])
            if indexed:db.foreign.create_index('key',name='join_key')
            metadata=raw_command(address,db.name,{'listCollections':1,'filter':{'name':'foreign'},'cursor':{}})
            command={'aggregate':'rows','pipeline':[*prefix,{'$lookup':{'from':'foreign','localField':'key','foreignField':'key','as':'joined'}},*suffix],'cursor':{'batchSize':size}}
            row={'case':[name,indexed,action,size],'collection_metadata_reply':metadata.raw.hex(),'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
            current=command
            for step in range(32):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                if step==0:
                    if action=='insert':db.foreign.insert_one({'_id':20,'key':1})
                    elif action in ['drop','recreate']:
                        db.foreign.drop()
                        if action=='recreate':db.foreign.insert_one({'_id':20,'key':1})
                    elif indexed:db.foreign.drop_index('join_key')
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows


def observe(rows,reference):pass

def normalized(rows):
    import copy,uuid
    results=[]
    for row in rows:
        metadata=BSON(bytes.fromhex(row['collection_metadata_reply'])).decode()
        identity=str(uuid.UUID(bytes=bytes(metadata['cursor']['firstBatch'][0]['info']['uuid'])))
        trace=copy.deepcopy(row['trace'])
        for item in trace:
            if item[0]=='error' and item[1]['code']==175 and 'collection dropped. UUID ' in item[1]['errmsg']:
                assert item[1]['errmsg'].endswith('collection dropped. UUID '+identity),(row['case'],item,identity)
                item[1]['errmsg']=item[1]['errmsg'][:-len(identity)]+'<FOREIGN_UUID>'
        results.append(trace)
    return results

def lookup_foreign_pins(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None)
        traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
