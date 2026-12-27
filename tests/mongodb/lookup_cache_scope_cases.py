from itertools import product
from bson import BSON
from bulk_write_cases import raw_command

def specs():
    sort={'$sort':{'_id':1}}
    project={'$project':{'_id':1,'key':1,'outer':'$$x'}}
    match={'$match':{'$expr':{'$eq':['$key','$$x']}}}
    base={'from':'foreign','as':'joined','let':{'x':'$key'}}
    modes={
        'uncorrelated':[sort],
        'correlated_first':[project,sort],
        'sort_then_correlated':[sort,project],
        'filter_then_correlated':[{'$match':{'key':1}},project,sort],
        'sort_then_match':[sort,match],
        'limit_then_correlated':[sort,{'$limit':2},project],
        'literal_variable':[{'$project':{'_id':1,'outer':{'$literal':'$$x'}}},sort],
        'shadowed_variable':[{'$project':{'_id':1,'outer':{'$let':{'vars':{'x':42},'in':'$$x'}}}},sort],
        'dead_variable':[{'$project':{'_id':1,'outer':{'$cond':[True,42,'$$x']}}},sort],
        'nested_correlated':[sort,{'$lookup':{'from':'foreign','let':{'y':'$$x'},'pipeline':[{'$match':{'$expr':{'$eq':['$key','$$y']}}},sort],'as':'nested'}}],
    }
    for name,pipeline in modes.items(): yield name,{**base,'pipeline':pipeline}
    nested={'$lookup':{'from':'foreign','let':{'y':'$$x'},'pipeline':[{'$match':{'$expr':{'$eq':['$key','$$y']}}},sort],'as':'nested'}}
    yield 'nested_correlated_first',{**base,'pipeline':[nested,sort]}
    shadow={'$lookup':{'from':'foreign','let':{'x':1},'pipeline':[{'$match':{'$expr':{'$eq':['$key','$$x']}}},sort],'as':'nested'}}
    yield 'nested_shadowed',{**base,'pipeline':[shadow,sort]}
    yield 'documents_correlated',{'as':'joined','let':{'x':'$_id'},'pipeline':[{'$documents':[{'outer':'$$x'}]}]}
    yield 'unused_throwing_binding',{**base,'let':{'x':{'$divide':[1,{'$subtract':[1,'$_id']}] }},'pipeline':[sort]}

def capture(address,client):
    rows=[]
    with client(address) as connection:
        db=connection.lookup_cache_scope
        included=['uncorrelated','correlated_first','sort_then_match','literal_variable',
                  'shadowed_variable','dead_variable','unused_throwing_binding',
                  'nested_correlated_first','nested_shadowed','documents_correlated']
        for (name,spec),action,batch_size in product((case for case in specs() if case[0] in included),['insert','update','drop','recreate'],[0,1]):
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id':i,'key':1} for i in range(4)])
            db.foreign.insert_many([{'_id':10,'key':1},{'_id':11,'key':1},{'_id':12,'key':2}])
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

def lookup_cache_scope(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client); observe(rows, expected is None)
        if expected is not None:
            differences = [row['case'] for row, wanted in zip(rows, expected, strict=True) if row['trace'] != wanted['trace']]
            assert not differences, (len(differences), differences[:20])
        expected = rows
    return len(expected)
