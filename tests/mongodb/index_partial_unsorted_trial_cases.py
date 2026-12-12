"""Unsorted partial-index multikey alternatives, limits and cursor batches."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from automatic_sort_cases import opening
from find_error_cases import trace

FILTERS=[{'key':{'$exists':True}},{'key':{'$gte':0}},{'m':1}]
QUERIES=[{'key':{'$gte':0,'$lte':1002}}, {'key':{'$in':[1,1001]}},
         {'key':{'$gte':1002,'$lt':2000}}, {'key':{'$eq':1,'$gt':500}}]

def scenarios():
    return product([4,102],range(4),[1,-1],[0,2],['find','aggregate'],[None,'candidate'],[0,1],range(3))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_unsorted_trials_probe
        for count,qi,direction,limit,kind,hint,batch,fi in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':count-i,'key':[i,i+1000],'m':1,'v':i} for i in range(count)]
            documents += [{'_id':-1,'key':[-100,-50],'m':0,'v':-1},{'_id':-2,'m':0,'v':-2}]
            db.rows.insert_many(documents)
            spec={'key':{'key':direction},'name':'candidate','partialFilterExpression':FILTERS[fi]}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            query={'$and':[QUERIES[qi],{'m':1}]}
            command=opening(kind,query,{'key':direction},{'_id':1,'v':1},batch,limit=limit,hint=hint)
            if kind=='find':del command['sort']
            else:command['pipeline']=[stage for stage in command['pipeline'] if '$sort' not in stage]
            explanation=raw_command(address,db.name,{'explain':command,'verbosity':'allPlansExecution'}).raw
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[count,qi,direction,limit,kind,hint,batch,fi],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'explain':explanation.hex(),'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_unsorted_trials(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
