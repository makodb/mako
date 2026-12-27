"""Partial-index membership changes during sorted cursor consumption."""
from itertools import product
from bson import BSON
from automatic_sort_cases import opening
from find_error_cases import trace

def scenarios():
    return product(['find','aggregate'],[False,True],[1,-1],[0,1],['leave','enter','move','reinsert','update','hide'])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_plan_lifetime_probe
        for kind,multikey,direction,batch,action in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':i,'k':[i,i+100] if multikey else i,'n':int(1<=i<=4),'v':i} for i in reversed(range(6))]
            db.rows.insert_many(documents)
            spec={'key':{'k':1},'name':'candidate','partialFilterExpression':{'n':1}}
            assert db.command({'createIndexes':'rows','indexes':[spec]})['ok']==1
            command=opening(kind,{'n':1},{'k':direction},{'_id':1,'v':1},batch)
            target=2 if direction==1 else 3
            def mutate():
                if action=='leave':db.rows.update_one({'_id':target},{'$set':{'n':0,'v':99}})
                elif action=='enter':db.rows.update_one({'_id':5 if direction==1 else 0},{'$set':{'n':1,'v':99}})
                elif action=='move':db.rows.update_one({'_id':target},{'$set':{'k':20 if direction==1 else -20,'v':99}})
                elif action=='reinsert':
                    db.rows.delete_one({'_id':target});db.rows.insert_one({'_id':target,'k':target,'n':1,'v':99})
                elif action=='update':db.rows.update_many({}, {'$set':{'v':99}})
                else:db.command({'collMod':'rows','index':{'name':'candidate','hidden':True}})
            observed=trace(db,command,mutate)
            rows.append({'case':[kind,multikey,direction,batch,action],
                         'documents':[BSON.encode(d).hex() for d in documents],
                         'index':BSON.encode(spec).hex(),'command':BSON.encode(command).hex(),
                         'trace':[BSON.encode(reply).hex() for reply in observed]})
        connection.drop_database(db.name)
    return rows

def normalized(rows):return [row['trace'] for row in rows]

def index_partial_plan_lifetimes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
