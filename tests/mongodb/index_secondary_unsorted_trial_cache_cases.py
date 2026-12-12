"""Unsorted ordinary and sparse multikey cache clearing, API modes and catalog invalidation."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening as sorted_opening

def opening(kind,query,sort,projection,batch):
    command=sorted_opening(kind,query,sort,projection,batch)
    if kind=='find':del command['sort']
    else:command['pipeline']=[stage for stage in command['pipeline'] if '$sort' not in stage]
    return command
from find_error_cases import trace

ACTIONS=['clear_all','clear_match','clear_wrong_sort','clear_wrong_projection','other_index','hide_unhide']
def scenarios():
    return (row for row in product(['find','aggregate'],ACTIONS,['query','projection'],[0,1,101],[False,True],[False,True],[False,True]) if not row[-1] or not row[-2] and not row[-3])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_secondary_unsorted_trial_cache_probe
        for kind,action,mode,batch,warm_strict,read_strict,sparse in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+200],'n':1} for i in reversed(range(1,151))]
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate',**({'sparse':True} if sparse else {})}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            expression={'$divide':[1,'$n']};query={'k':{'$gte':1,'$lte':300}}
            if mode=='query':query={'$and':[query,{'$expr':{'$gt':[expression,0]}}]}
            projection={'_id':1,**({'r':expression} if mode=='projection' else {})}
            warm=opening(kind,query,{'k':1},projection,1000)
            if warm_strict:warm.update(apiVersion='1',apiStrict=True)
            for _ in range(2):
                reply=db.command(warm);assert not reply['cursor']['id']
            mutations=[]
            if action.startswith('clear'):
                command={'planCacheClear':'rows'}
                if action!='clear_all':
                    command.update(query=query,sort={'k':-1} if action=='clear_wrong_sort' else {},
                                   projection={'_id':1,'other':1} if action=='clear_wrong_projection' else projection)
                mutations.append(command)
            elif action=='other_index':mutations.append({'createIndexes':'rows','indexes':[{'key':{'n':1},'name':'other'}]})
            else:
                mutations.extend([{'collMod':'rows','index':{'name':'candidate','hidden':value}} for value in [True,False]])
            for command in mutations:assert db.command(command)['ok']==1
            db.rows.update_one({'_id':90},{'$set':{'n':0}})
            command=opening(kind,query,{'k':1},projection,batch)
            if read_strict:command.update(apiVersion='1',apiStrict=True)
            observed=trace(db,command)
            rows.append({'case':[kind,action,mode,batch,warm_strict,read_strict,sparse],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'warm':BSON.encode(warm).hex(),
                         'mutations':[BSON.encode(d).hex() for d in mutations],
                         'command':BSON.encode(command).hex(),'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_secondary_unsorted_trial_cache(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
