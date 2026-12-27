"""Partial compound indexes, ordered scans, merged bounds and warm cursor reads."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening
from find_error_cases import trace

PATTERNS=[{'k':1,'n':1},{'k':-1,'n':1},{'n':1,'k':1},{'n':-1,'k':1}]
QUERIES=[{'m':1}, {'m':1,'n':1}, {'m':1,'n':{'$in':[0,1]}},
         {'m':1,'k':{'$gte':2,'$lte':1004}}, {'m':1,'n':1,'k':{'$gte':2,'$lte':1004}}]

def scenarios():
    return product(['find','aggregate'],range(4),[False,True],range(5),[1,-1],[0,1],[0,2])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_plan_compound_probe
        for kind,pattern,multikey,qi,direction,batch,warm_count in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+1000] if multikey else i,'n':i%2,'m':1,'v':i}
                       for i in reversed(range(8))]
            documents += [{'_id':-1,'k':-1,'n':1,'m':0,'v':-1}]
            db.rows.insert_many(documents)
            spec={'key':PATTERNS[pattern],'name':'candidate','partialFilterExpression':{'m':1}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            warm=opening(kind,QUERIES[qi],{'k':direction},{'_id':1,'v':1},1000)
            for _ in range(warm_count):
                reply=db.command(warm);assert not reply['cursor']['id']
            command=opening(kind,QUERIES[qi],{'k':direction},{'_id':1,'v':1},batch)
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[kind,pattern,multikey,qi,direction,batch,warm_count],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'warm':BSON.encode(warm).hex(),'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_plan_compound(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
