from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def specs():
    sort={'$sort':{'_id':1}}
    project={'$project':{'_id':1,'key':1,'outer':'$$x'}}
    match={'$match':{'$expr':{'$eq':['$key','$$x']}}}
    nested={'$lookup':{'from':'foreign','let':{'y':'$$x'},'pipeline':[match,sort],'as':'nested'}}
    nested['$lookup']['pipeline']=[{'$match':{'$expr':{'$eq':['$key','$$y']}}},sort]
    base={'from':'foreign','as':'joined','let':{'x':'$_id'}}
    modes={
        'sort_then_correlated':[sort,project],
        'filter_then_correlated':[{'$match':{'key':1}},project,sort],
        'limit_then_correlated':[sort,{'$limit':2},project],
        'nested_sorted':[nested,sort],
        'nested_unsorted':[nested],
        'nested_output_sort':[nested,{'$sort':{'nested._id':1,'_id':1}}],
        'project_then_correlated':[{'$project':{'_id':1,'key':1}},project,sort],
        'set_then_correlated':[{'$set':{'extra':42}},project,sort],
        'group_then_correlated':[{'$group':{'_id':'$key','n':{'$sum':1}}},project,sort],
        'unwind_then_correlated':[{'$unwind':'$items'},project,sort],
        'sort_conditional_fields':[sort,{'$project':{'_id':1,'v':{'$cond':[{'$eq':['$$x',0]},'$left','$right']}}}],
        'match_conditional_fields':[{'$match':{'key':1}},{'$project':{'_id':1,'v':{'$cond':[{'$eq':['$$x',0]},'$left','$right']}}},sort],
        'sort_correlated_filter_limit':[sort,match,{'$limit':1}],
        'sort_correlated_projection_limit':[sort,project,{'$limit':1}],
        'set_correlated_filter_limit':[{'$set':{'extra':42}},match,{'$limit':1},sort],
        'sort_dead_variable':[sort,{'$project':{'_id':1,'outer':{'$cond':[True,42,'$$x']}}}],
        'noop_match_correlated':[{'$match':{}},project,sort],
        'zero_skip_correlated':[{'$skip':0},project,sort],
        'filter_project_correlated':[{'$match':{'key':1}},{'$project':{'_id':1,'key':1}},project,sort],
        'sort_unwind_correlated':[sort,{'$unwind':'$items'},project],
    }
    for name,pipeline in modes.items():yield name,{**base,'pipeline':pipeline}

def capture(address,client):
    rows=[]
    with client(address) as connection:
        db=connection.lookup_cache_prefix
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

def lookup_cache_prefix(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True) if row['trace'] != wanted['trace']]
            assert not differences, (len(differences), differences[:20])
        expected = rows
    return len(expected)
