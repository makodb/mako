"""Session cursor ownership across connections, rejection recovery and closing."""
from itertools import product
from bson import BSON,Binary,Int64
from aggregate_cases import compare
from bulk_write_cases import raw_command
from session_metadata_cases import a,b,uid,summary


def observe(rows,reference):pass


def session_cursors(addresses,client):
    expected=None
    identities=[None,{'id':a},{'id':b},{'id':a,'uid':uid},{'id':a,'uid':Binary(b'a'*32)}]
    for address in reversed(addresses):
        actual,labels,captures=[],[],[]
        with client(address) as connection:
            connection.drop_database('session_cursor')
            db=connection.session_cursor
            db.rows.insert_many([{'_id':i,'n':10-i,'m':i} for i in range(8)])
            db.rows.create_index('n');db.rows.create_index('m')
            db.other.insert_one({'_id':1})
            db.other2.insert_one({'_id':2});db.other3.insert_one({'_id':3})
            commands=[('find',{'find':'rows','sort':{'_id':1},'batchSize':0}),
                ('secondary',{'find':'rows','hint':'n_1','sort':{'n':1},'batchSize':0}),
                ('sorted',{'find':'rows','sort':{'n':-1,'m':1},'batchSize':0}),
                ('aggregate',{'aggregate':'rows','pipeline':[{'$sort':{'_id':1}}],'cursor':{'batchSize':0}}),
                ('collections',{'listCollections':1,'cursor':{'batchSize':0}}),
                ('indexes',{'listIndexes':'rows','cursor':{'batchSize':0}}),
                ('bulk',{'bulkWrite':1,'ops':[{'update':0,'filter':{'_id':i},'updateMods':{'$set':{'m':i}}} for i in range(8)],'nsInfo':[{'ns':'session_cursor.rows'}],'errorsOnly':False,'cursor':{'batchSize':0}})]
            catalog_command={'listCollections':1,'cursor':{'batchSize':1000}}
            catalog_reply=raw_command(address,db.name,catalog_command)
            catalog=list(catalog_reply['cursor']['firstBatch'])
            assert len(catalog)==4 and catalog_reply['cursor']['id']==0
            catalog_value=summary({'rows':sorted(catalog,key=lambda row:row['name'])})
            actual.append(catalog_value);labels.append(['catalog_contents'])
            captures.append({'case':['catalog_contents'],'database':db.name,'command':BSON.encode(catalog_command).hex(),'reply':catalog_reply.raw.hex(),'summary':catalog_value})
            catalog_position=0
            def record(label,command,database,cid=0):
                nonlocal catalog_position
                reply=raw_command(address,database,command)
                normalized=dict(reply)
                if 'errmsg' in normalized and cid:
                    normalized['errmsg']=normalized['errmsg'].replace(f'cursor {cid},','cursor <id>,')
                if kind=='collections' and 'nextBatch' in reply.get('cursor',{}):
                    batch=list(reply['cursor']['nextBatch'])
                    # listCollections does not promise a cross-engine order.
                    # Check each row against this engine's independently read
                    # catalog order, including position after rejected getMore.
                    assert [row.raw for row in batch]==[row.raw for row in catalog[catalog_position:catalog_position+len(batch)]]
                    catalog_position+=len(batch)
                    normalized['cursor']=dict(reply['cursor'])
                    normalized['cursor']['nextBatch']=[{'catalogRow':True} for row in batch]
                value=summary(normalized);labels.append(label);actual.append(value)
                captures.append({'case':label,'database':database,'command':BSON.encode(command).hex(),'reply':reply.raw.hex(),'cursor_id':str(cid),'summary':value})
                return reply
            for (kind,base),first,second in product(commands,range(len(identities)),range(len(identities))):
                database='admin' if kind=='bulk' else db.name
                label=[kind,first,second]
                catalog_position=0
                start=dict(base)
                if identities[first] is not None:start['lsid']=identities[first]
                opened=record([*label,'open'],start,database)
                assert opened['ok']==1,dict(opened)
                cid=opened['cursor']['id'];assert cid
                collection=opened['cursor']['ns'].split('.',1)[1]
                more={'getMore':cid,'collection':collection,'batchSize':1}
                if identities[second] is not None:more['lsid']=identities[second]
                reply=record([*label,'other'],more,database,cid)
                if not reply['ok']:
                    # Session ownership has priority over the namespace/API checks.
                    record([*label,'namespace'],dict(more,collection='wrong'),database,cid)
                    record([*label,'api'],dict(more,apiVersion='1',apiStrict=True),database,cid)
                more={'getMore':cid,'collection':collection,'batchSize':1}
                if identities[first] is not None:more['lsid']=identities[first]
                recovered=record([*label,'recover'],more,database,cid)
                assert recovered['ok']==1 and recovered['cursor']['nextBatch'],dict(recovered)
                kill={'killCursors':collection,'cursors':[cid]}
                if identities[second] is not None:kill['lsid']=identities[second]
                killed=raw_command(address,database,kill)
                assert list(killed['cursorsKilled'])==[cid],dict(killed)
                # Store token-bearing close replies separately and compare the
                # exact arrays after mapping this run's cursor to a fixed token.
                normalized=dict(killed);normalized['cursorsKilled']=[Int64(1)]
                value=summary(normalized);actual.append(value);labels.append([*label,'kill'])
                captures.append({'case':[*label,'kill'],'database':database,'command':BSON.encode(kill).hex(),'reply':killed.raw.hex(),'cursor_id':str(cid),'summary':value})
                missing=raw_command(address,database,more)
                assert missing['code']==43,dict(missing)
            assert list(db.rows.find().sort('_id',1))==[{'_id':i,'n':10-i,'m':i} for i in range(8)]
            connection.drop_database(db.name)
        observe(captures,expected is None);compare(actual,expected,labels);expected=actual
    return len(actual)
