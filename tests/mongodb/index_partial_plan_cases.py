"""Automatic partial-index eligibility observed through cursor batches and updates."""
from copy import deepcopy
from itertools import product
from bson import BSON
from automatic_sort_cases import opening
from find_error_cases import trace

FILTERS = [
    {'n': 1}, {'n': {'$exists': True}}, {'n': {'$gt': 0}}, {'n': {'$gte': 0}},
    {'n': {'$in': [0, 1]}}, {'$and': [{'n': {'$gt': 0}}, {'m': 1}]},
    {'$or': [{'n': 1}, {'m': 1}]}, {'n': {'$type': 'number'}},
]
QUERIES = [
    {}, {'n': 1}, {'n': 2}, {'n': None}, {'n': {'$gt': 0}}, {'n': {'$gte': 0}},
    {'n': {'$gt': 1}}, {'n': {'$gte': 1}}, {'n': {'$in': [0, 1]}},
    {'n': {'$in': [1, 2]}}, {'n': {'$exists': True}}, {'n': {'$ne': None}},
    {'n': {'$type': 'number'}}, {'n': {'$type': 'int'}},
    {'$and': [{'n': {'$gt': 0}}, {'m': 1}]},
    {'$or': [{'n': 1}, {'m': 1}]}, {'$or': [{'n': 1}, {'n': 2}]},
    {'n': {'$type': 'array'}}, {'n': {'$exists': False}},
    {'$and': [{'n': {'$exists': True}}, {'n': None}]},
]

def scenarios():
    return product(range(len(FILTERS)),range(len(QUERIES)),['n','k'],['find','aggregate'],[0,1])

def replace_path(value,path):
    if isinstance(value,dict): return {path if k=='n' else k:replace_path(v,path) for k,v in value.items()}
    if isinstance(value,list): return [replace_path(v,path) for v in value]
    return value

def capture(address,client,rows=None):
    if rows is None: rows=[]
    with client(address) as connection:
        db=connection.index_partial_plan_probe
        for fi,qi,path,kind,batch in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':i-4,'m':i%2,'v':i} for i in reversed(range(10))]
            values=[None,-1,0,1,2,3,[0,2],[],"one"]
            for document in documents:
                if document['_id']<len(values): document['n']=deepcopy(values[document['_id']])
            db.rows.insert_many(documents)
            partial=replace_path(FILTERS[fi],path)
            query=replace_path(QUERIES[qi],path)
            specification={'key':{'k':1},'name':'candidate','partialFilterExpression':partial}
            created=db.command({'createIndexes':'rows','indexes':[specification]})
            assert created['ok']==1
            command=opening(kind,query,{'k':1},{'_id':1,'v':1},batch)
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[fi,qi,path,kind,batch],
                'documents':[BSON.encode(d).hex() for d in documents],
                'index':BSON.encode(specification).hex(),'command':BSON.encode(command).hex(),
                'mutation':BSON.encode({'$set':{'v':99}}).hex(),
                'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    return [row['trace'] for row in rows]

def index_partial_plans(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
