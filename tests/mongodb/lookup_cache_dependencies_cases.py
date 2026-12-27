from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def specs():
    sort={'$sort':{'_id':1}}
    expr={'$eq':['$computed','$$x']}
    set={'$set':{'computed':'$key'}}
    base={'from':'foreign','as':'joined','let':{'x':'$_id'}}
    modes={
        'split_implicit':[set,{'$match':{'key':1,'$expr':expr}},sort],
        'split_and':[set,{'$match':{'$and':[{'key':1},{'$expr':expr}]}},sort],
        'split_or':[set,{'$match':{'key':1,'$or':[{'$expr':expr},{'computed':99}]}},sort],
        'split_dead_variable':[set,{'$match':{'key':1,'$expr':{'$cond':[True,{'$eq':['$computed',1]},'$$x']}}},sort],
        'split_project':[{'$project':{'_id':1,'key':1,'computed':{'$add':['$key',1]}}},{'$match':{'key':1,'$expr':expr}},sort],
        'split_unwind':[{'$unwind':'$items'},{'$match':{'key':1,'$expr':{'$eq':['$items','$$x']}}},sort],
    }
    for name,pipeline in modes.items():yield name,{**base,'pipeline':pipeline}
    documents={'$documents':[{'_id':1,'k':1},{'_id':2,'k':2}]}
    nested={'$lookup':{'from':'foreign','pipeline':[sort],'as':'nested'}}
    project={'$project':{'_id':1,'nested':1,'outer':'$$x'}}
    base={'as':'joined','let':{'x':'$_id'}}
    yield 'documents_nested_prefix',{**base,'pipeline':[documents,nested,project]}
    yield 'documents_group_prefix',{**base,'pipeline':[documents,{'$group':{'_id':None}},nested,project]}
    yield 'documents_limit_prefix',{**base,'pipeline':[documents,{'$limit':1},nested,project]}
    correlated={'$lookup':{'from':'foreign','let':{'y':'$$x'},'pipeline':[{'$match':{'$expr':{'$eq':['$key','$$y']}}},sort],'as':'nested'}}
    yield 'documents_correlated_nested',{**base,'pipeline':[documents,correlated,project]}
    yield 'documents_correlated_source',{**base,'pipeline':[{'$documents':[{'_id':'$$x'}]},nested,project]}
    yield 'documents_nested_then_filter',{**base,'pipeline':[documents,nested,{'$match':{'$expr':{'$eq':['$k','$$x']}}},project]}

def capture(address,client):
    rows=[]
    with client(address) as connection:
        db=connection.lookup_cache_dependencies
        for (name,spec),action,batch_size in product(specs(),['insert','update','drop','recreate'],[0,1]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':1} for i in range(4)])
            db.foreign.insert_many([{'_id':10+i,'key':1 if i<2 else 2,'left':10+i,'right':20+i,'items':[i,i+1]} for i in range(3)])
            command={'aggregate':'rows','pipeline':[{'$sort':{'_id':1}},{'$lookup':spec}],'cursor':{'batchSize':batch_size}}
            row={'case':[name,action,batch_size],'command':BSON.encode(command).hex(),'replies':[],'trace':[]};rows.append(row)
            current=command
            for step in range(12):
                reply=raw_command(address,db.name,current);row['replies'].append(reply.raw.hex())
                decoded=BSON(reply.raw).decode()
                if not decoded['ok']:
                    row['trace'].append(['error',decoded]);break
                cursor=decoded['cursor'];batch=cursor.get('firstBatch',cursor.get('nextBatch'))
                row['trace'].append([bool(cursor['id']),cursor['ns'],[BSON.encode(value).hex() for value in batch]])
                if step==0:
                    if action=='insert': db.foreign.insert_one({'_id':13,'key':1})
                    elif action=='update': db.foreign.update_one({'_id':10},{'$set':{'key':3}})
                    else:
                        db.foreign.drop()
                        if action=='recreate':db.foreign.insert_one({'_id':13,'key':1})
                if not cursor['id']:break
                current={'getMore':cursor['id'],'collection':'rows','batchSize':1}
            else:raise AssertionError(('cursor did not exhaust',row['case']))
        connection.drop_database(db.name)
    return rows


def observe(rows, reference): pass

def lookup_cache_dependencies(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True) if row['trace'] != wanted['trace']]
            assert not differences, (len(differences), differences[:20])
        expected = rows
    return len(expected)
