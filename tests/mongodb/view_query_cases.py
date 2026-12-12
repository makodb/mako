"""Read command options through direct and nested views with explicit result order."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def pipelines():
    return [[],[{'$match':{'key':{'$gte':1}}}],
        [{'$project':{'_id':1,'key':1,'twice':{'$multiply':['$key',2]}}}],
        [{'$sort':{'key':-1,'_id':1}},{'$skip':1},{'$limit':3}],
        [{'$unwind':{'path':'$items','preserveNullAndEmptyArrays':True}}]]


def commands():
    options=[{}, {'sort':{'key':-1,'_id':1}}, {'filter':{'key':1}},
        {'projection':{'_id':1,'key':1}}, {'projection':{'key':0}},
        {'projection':{'value':{'$add':['$key',10]},'_id':1}},
        {'skip':1}, {'limit':2}, {'skip':1,'limit':2},
        {'batchSize':0}, {'batchSize':1}, {'batchSize':2},
        {'singleBatch':True,'batchSize':1},
        {'let':{'value':1},'filter':{'$expr':{'$eq':['$key','$$value']}}},
        {'hint':{'_id':1}}, {'hint':'missing'}, {'hint':{'$natural':-1}},
        {'sort':{'$natural':1}}, {'sort':{'$natural':-1}},
        {'skip':-1}, {'limit':1.5}, {'batchSize':-1},
        {'projection':{'_id':1,'key':1,'items':0}},
        {'comment':{'source':'view-query-probe'}}, {'allowDiskUse':False},
        {'collation':{'locale':'simple'}}, {'returnKey':True},
        {'showRecordId':True}, {'min':{'_id':1},'max':{'_id':4},'hint':{'_id':1}},
        {'noCursorTimeout':True}, {'allowPartialResults':True},
        {'tailable':True}, {'awaitData':True}, {'oplogReplay':True}]
    for options in options:
        yield {'find':'v','filter':{},'sort':{'_id':1},**options}
    pipelines_=[[],[{'$match':{'key':1}}],[{'$limit':2}],
        [{'$project':{'_id':1,'key':1}}],[{'$project':{'_id':1,'value':{'$divide':[1,0]}}}]]
    for pipeline,hint in product(pipelines_,[None,{'_id':1},'missing']):
        command={'aggregate':'v','pipeline':[{'$sort':{'_id':1}},*pipeline],'cursor':{}}
        if hint is not None:command['hint']=hint
        yield command


def scenarios():
    for pipeline,nested,present,strict in product(range(5),[False,True],[False,True],[False,True]):
        for index,command in enumerate(commands()):
            yield [pipeline,nested,present,strict,index],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.view_query_probe;previous=None
        for case,command in scenarios():
            group=case[:4]
            if group!=previous:
                connection.drop_database(db.name)
                if case[2]:db.base.insert_many([{'_id':i,'key':i%3,'items':[i,i+1]} for i in range(6)])
                setup=[];source='base'
                if case[1]:
                    reply=raw_command(address,db.name,{'create':'nested','viewOn':'base','pipeline':[{'$match':{'_id':{'$gte':1}}}]})
                    setup.append(reply.raw.hex());source='nested'
                reply=raw_command(address,db.name,{'create':'v','viewOn':source,'pipeline':pipelines()[case[0]]})
                setup.append(reply.raw.hex());previous=group
            if case[3]:command.update(apiVersion='1',apiStrict=True)
            row={'case':case,'request':BSON.encode(command).hex(),'trace':list(setup)};rows.append(row)
            reply=raw_command(address,db.name,command);row['trace'].append(reply.raw.hex());body=BSON(reply.raw).decode()
            batches=0
            while body.get('cursor',{}).get('id',0):
                cursor=body['cursor'];request={'getMore':cursor['id'],'collection':'v','batchSize':101}
                if case[3]:request.update(apiVersion='1',apiStrict=True)
                reply=raw_command(address,db.name,request);row['trace'].append(reply.raw.hex());body=BSON(reply.raw).decode()
                batches+=1;assert batches<32,case
        connection.drop_database(db.name)
    return rows


def view_queries(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
