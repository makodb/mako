"""Partial sort trials retain skip, limit and cached-plan cardinality semantics."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening
from find_error_cases import trace

QUERIES=[{'k':{'$gte':0,'$lte':1002}}, {'k':{'$gte':1002,'$lt':2000}},
         {'k':{'$eq':1,'$gt':500}}]

def scenarios():
    return product(['find','aggregate'],[4,128],range(3),[1,-1],[(1,0),(1,2),(102,5)],[0,1],[0,2])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_plan_cardinality_probe
        for kind,count,qi,direction,(skip,limit),batch,warm_count in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+1000],'m':1,'v':i} for i in range(count)]
            documents += [{'_id':-1,'k':[-1,1001],'m':0,'v':-1}]
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate','partialFilterExpression':{'m':1}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'$and':[QUERIES[qi],{'m':1}]}
            warm=opening(kind,query,{'k':direction},{'_id':1,'v':1},1000)
            for _ in range(warm_count):
                reply=db.command(warm);assert not reply['cursor']['id']
            command=opening(kind,query,{'k':direction},{'_id':1,'v':1},batch,skip=skip,limit=limit)
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[kind,count,qi,direction,[skip,limit],batch,warm_count],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'warm':BSON.encode(warm).hex(),'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_plan_cardinality(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
