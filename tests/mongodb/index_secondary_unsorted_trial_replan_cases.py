"""Unsorted multikey cached scans replan after a small limit or changed membership."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening as sorted_opening

def opening(kind,query,sort,projection,batch,**options):
    command=sorted_opening(kind,query,sort,projection,batch,**options)
    if kind=='find':del command['sort']
    else:command['pipeline']=[stage for stage in command['pipeline'] if '$sort' not in stage]
    return command
from find_error_cases import trace

def scenarios():return product(['find','aggregate'],[1,2],[1,-1],[0,1],['none','insert','remove','leave','enter'],[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_secondary_unsorted_trial_replan_probe
        for kind,warm_limit,direction,batch,action,sparse in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+1000],'n':int(i<128),'v':i} for i in range(160)]
            db.rows.insert_many(documents)
            spec={'key':{'k':direction},'name':'candidate',**({'sparse':True} if sparse else {})}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'k':{'$gte':0,'$lte':1100},'n':1};projection={'_id':1,'v':1}
            warm=opening(kind,query,{'k':direction},projection,1000,limit=warm_limit)
            for _ in range(2):
                reply=db.command(warm);assert not reply['cursor']['id']
            if action=='insert':db.rows.insert_many([{'_id':i,'k':[i,i+1000],'n':1,'v':i} for i in range(160,192)])
            elif action=='remove':db.rows.delete_many({'_id':{'$lt':64}})
            elif action=='leave':db.rows.update_many({'_id':{'$lt':64}},{'$set':{'n':0}})
            elif action=='enter':db.rows.update_many({'n':0},{'$set':{'n':1}})
            command=opening(kind,query,{'k':direction},projection,batch)
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[kind,warm_limit,direction,batch,action,sparse],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'warm':BSON.encode(warm).hex(),
                         'command':BSON.encode(command).hex(),'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_secondary_unsorted_trial_replans(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
