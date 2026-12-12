"""Unsorted automatic partial-index access paths with ordinary-index controls."""
from itertools import product
from bson import BSON
from find_error_cases import trace

FILTERS=[None,{'k':{'$exists':True}},{'k':{'$gt':0}},{'m':1},{'$or':[{'k':1},{'m':1}]}]
QUERIES=[{}, {'k':1}, {'k':{'$gte':0}}, {'k':{'$in':[1,4]}},
         {'$and':[{'k':{'$gt':0}},{'m':1}]}, {'$or':[{'k':1},{'m':1}]},
         {'k':{'$exists':False}}, {'k':None}]

def scenarios():return product(['find','aggregate'],[False,True],range(5),range(8),[0,1],[None,{'$natural':1},'candidate'])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_unsorted_probe
        for kind,multikey,fi,qi,batch,hint in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[(3*i)%8,(3*i)%8+10] if multikey else (3*i)%8,'m':i%2,'v':i} for i in reversed(range(8))]
            documents += [{'_id':-1,'m':1,'v':-1},{'_id':-2,'k':None,'m':0,'v':-2}]
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate'}
            if FILTERS[fi] is not None:spec['partialFilterExpression']=FILTERS[fi]
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            if kind=='find':command={'find':'rows','filter':QUERIES[qi],'projection':{'_id':1,'v':1},'batchSize':batch}
            else:command={'aggregate':'rows','pipeline':[{'$match':QUERIES[qi]},{'$project':{'_id':1,'v':1}}],'cursor':{'batchSize':batch}}
            if hint is not None:command['hint']=hint
            observed=trace(db,command,lambda:db.rows.update_many({}, {'$set':{'v':99}}))
            rows.append({'case':[kind,multikey,fi,qi,batch,hint],'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

# The reference planner selected these query numbers for both array layouts.
# Natural order is storage-specific; compare automatic scans with the same
# engine using the selected access path. Hinted index replies stay exact.
INDEX_QUERIES={0:{1,2,3,4,6,7},1:{1,2,3,4},2:{1,3,4},3:{4},4:{1,4}}

def case_key(case):
    import json
    return json.dumps(case,separators=(',',':'),sort_keys=True)

def normalized(rows):
    by_case={case_key(row['case']):row for row in rows}
    automatic=[];hinted=[]
    for row in rows:
        kind,multikey,fi,qi,batch,hint=row['case']
        if hint is None:
            selected='candidate' if qi in INDEX_QUERIES[fi] else {'$natural':1}
            control=by_case[case_key([kind,multikey,fi,qi,batch,selected])]
            automatic.append(row['trace']==control['trace'])
        elif hint=='candidate':hinted.append(row['trace'])
    assert len(automatic)==len(hinted)==320
    return automatic+hinted

def labels(rows):
    return [['automatic',*r['case'][:-1]] for r in rows if r['case'][-1] is None]+[
        ['hinted',*r['case'][:-1]] for r in rows if r['case'][-1]=='candidate']

def index_partial_unsorted_reads(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is None:assert all(actual[:320]),'reference access-path controls differ'
        else:
            differences=[label for label,a,e in zip(labels(rows),actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
