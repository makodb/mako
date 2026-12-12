"""Ordinary and sparse unsorted error timing before and after plan-cache warming."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening as sorted_opening

def opening(kind,query,sort,projection,batch):
    command=sorted_opening(kind,query,sort,projection,batch)
    if kind=='find':del command['sort']
    else:command['pipeline']=[stage for stage in command['pipeline'] if '$sort' not in stage]
    return command
from find_error_cases import trace

def scenarios():
    return product(['find','aggregate'],[False,True],['query','projection'],[0,1,101],[1,90,150],[0,2],[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_secondary_unsorted_trial_error_probe
        for kind,multikey,mode,batch,bad,warm,sparse in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+200] if multikey else i,'n':1} for i in reversed(range(1,151))]
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate',**({'sparse':True} if sparse else {})}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            expression={'$divide':[1,'$n']};query={'k':{'$gte':1,'$lte':350}}
            if mode=='query':query={'$and':[query,{'$expr':{'$gt':[expression,0]}}]}
            projection={'_id':1,**({'r':expression} if mode=='projection' else {})}
            for _ in range(warm):
                result=db.command(opening(kind,query,{'k':1},projection,1000));assert not result['cursor']['id']
            db.rows.update_one({'_id':bad},{'$set':{'n':0}})
            command=opening(kind,query,{'k':1},projection,batch)
            observed=trace(db,command)
            rows.append({'case':[kind,multikey,mode,batch,bad,warm,sparse],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_secondary_unsorted_trial_errors(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
