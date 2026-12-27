"""Outer collection changes across lookup cursor batches."""
from itertools import product
import copy,uuid
from bson import BSON
from bulk_write_cases import raw_command

def shapes():
    yield 'plain',[],[],False
    yield 'project_before',[{'$project':{'_id':1,'key':1,'version':1}}],[],False
    yield 'project_after',[],[{'$project':{'_id':1,'key':1,'version':1,'joined':1}}],False
    yield 'sort_before',[{'$sort':{'_id':-1}}],[],False
    yield 'sort_after',[],[{'$sort':{'_id':-1}}],False
    yield 'group_before',[{'$group':{'_id':None,'key':{'$first':'$key'},'n':{'$sum':1},'version':{'$sum':'$version'}}}],[],False
    yield 'group_after',[],[{'$group':{'_id':None,'n':{'$sum':1},'version':{'$sum':'$version'},'hits':{'$sum':{'$size':'$joined'}}}}],False
    yield 'limit_after',[],[{'$limit':3}],False
    yield 'classic_set',[{'$set':{'classic':True}}],[],False
    yield 'pipeline_empty',[],[],True

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.lookup_outer
        for (name,prefix,suffix,pipeline),indexed,action,size in product(shapes(),[False,True],['insert','update','delete','drop','recreate'],[0,1,3]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':i%3,'version':0} for i in range(40)])
            db.foreign.insert_many([{'_id':10+i,'key':i%3} for i in range(6)])
            if indexed:db.foreign.create_index('key',name='join_key')
            metadata={name:raw_command(address,db.name,{'listCollections':1,'filter':{'name':name},'cursor':{}}).raw.hex() for name in ['rows','foreign']}
            spec={'from':'foreign','localField':'key','foreignField':'key','as':'joined'}
            if pipeline:spec['pipeline']=[]
            command={'aggregate':'rows','pipeline':[*prefix,{'$lookup':spec},*suffix],'cursor':{'batchSize':size}}
            row={'case':[name,indexed,action,size],'collection_metadata_replies':metadata,'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
            current=command
            for step in range(96):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex());decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(document).hex() for document in batch]])
                if step==0:
                    if action=='insert':db.rows.insert_many([{'_id':40+i,'key':1,'version':1} for i in range(4)])
                    elif action=='update':db.rows.update_many({'_id':{'$gte':1}},{'$set':{'key':2,'version':1}})
                    elif action=='delete':db.rows.delete_many({'_id':{'$gte':1}})
                    else:
                        db.rows.drop()
                        if action=='recreate':db.rows.insert_one({'_id':99,'key':1,'version':1})
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    result=[]
    for row in rows:
        identities={}
        for name,encoded in row['collection_metadata_replies'].items():
            metadata=BSON(bytes.fromhex(encoded)).decode()
            identities[str(uuid.UUID(bytes=bytes(metadata['cursor']['firstBatch'][0]['info']['uuid'])))]=name
        trace=copy.deepcopy(row['trace'])
        for item in trace:
            if item[0]=='error' and item[1]['code']==175 and 'collection dropped. UUID ' in item[1]['errmsg']:
                identity=item[1]['errmsg'].rsplit('collection dropped. UUID ',1)[1]
                assert identity in identities,(row['case'],item,identities)
                item[1]['errmsg']=item[1]['errmsg'][:-len(identity)]+'<'+identities[identity].upper()+'_UUID>'
        result.append(trace)
    return result

def observe(rows,reference):pass

def lookup_outer_changes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);observe(rows,expected is None);traces=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,trace,wanted in zip(rows,traces,expected,strict=True) if trace!=wanted]
            assert not differences,(len(differences),differences[:20])
        expected=traces
    return len(expected)
