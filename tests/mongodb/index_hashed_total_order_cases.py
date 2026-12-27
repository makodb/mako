"""Reference audit of hashed reads with unique sort tie-breakers."""
from datetime import datetime,timezone
from itertools import product
from bson import BSON,Binary,Decimal128,Int64,MaxKey,MinKey,Regex
from bulk_write_cases import raw_command

def patterns():
    return [{'k':'hashed'},{'p':1,'k':'hashed'},{'k':'hashed','p':-1},{'_id':'hashed'}]

def queries():
    return [{},{'k':None},{'k':2.1},{'k':{'$in':[2.1,2.9]}},
            {'k':{'$gt':1,'$lt':3}},{'k':{'$exists':False}},
            {'k':{'$exists':True}},{'k':{'$ne':2}},{'k':'a'},
            {'k':{'$in':['a','b']}},{'k':{'$type':'number'}},
            {'k.x':1},{'k':{'x':[1,2]}},{'p':1,'k':2.1},
            {'_id':0},{'_id':{'$in':[0,1,2]}}]

def documents():
    values=[None,0,.1,-.9,1,1.2,1.9,2,2.1,2.9,-1,-1.2,-1.9,-2,
            Int64(2**53+1),Decimal128('2.3'),Decimal128('-0'),
            'a','A','b',{'x':1},{'x':[1,2]},Binary(b'abc'),Regex('^a'),
            datetime(2020,1,1,tzinfo=timezone.utc),True,False,MinKey(),MaxKey()]
    return [{'_id':0,'p':0,'m':1}]+[{'_id':i+1,'k':value,'p':i%2,'m':1} for i,value in enumerate(values)]+[
        {'_id':100,'k':2.1,'p':1,'m':0},{'_id':101,'k':'a','p':0,'m':0}]

def scenarios():
    return product(range(4),range(3),range(16),[False,True],range(4))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    options=[{}, {'sparse':True}, {'partialFilterExpression':{'m':1}}]
    sorts=[{'_id':1},{'p':1,'k':1,'_id':1},{'k':1,'_id':1},{'_id':-1}]
    with client(address) as connection:
        db=connection.index_hashed_total_order_probe;previous=None;setup=None
        for ki,oi,qi,hinted,si in scenarios():
            if previous!=(ki,oi):
                connection.drop_database(db.name)
                spec={'key':patterns()[ki],'name':'candidate',**options[oi]}
                commands=[{'insert':'rows','documents':documents()},
                          {'createIndexes':'rows','indexes':[spec]}]
                setup=[raw_command(address,db.name,command).raw.hex() for command in commands]
                assert all(BSON(bytes.fromhex(raw)).decode()['ok']==1 for raw in setup)
                previous=(ki,oi)
            query={**queries()[qi],'m':1};sort=sorts[si];hint={'hint':'candidate'} if hinted else {}
            projection={'_id':1,'k':1,'p':1}
            pipeline=[{'$match':query}]+([{'$sort':sort}] if sort is not None else [])+[{'$project':projection}]
            find={'find':'rows','filter':query,'projection':projection,'batchSize':1000,**hint}
            if sort is not None:find['sort']=sort
            commands=[find,{'aggregate':'rows','pipeline':pipeline,'cursor':{'batchSize':1000},**hint},
                      {'count':'rows','query':query,**hint},
                      {'distinct':'rows','key':'k','query':query,**hint}]
            row={'case':[ki,oi,qi,hinted,si],'index':BSON.encode(spec).hex(),'setup':setup,
                 'commands':[BSON.encode(command).hex() for command in commands],'trace':[]}
            rows.append(row)
            for command in commands:
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
            row['explain']=raw_command(address,db.name,{'explain':find,'verbosity':'executionStats'}).raw.hex()
        connection.drop_database(db.name)
    return rows


def index_hashed_total_order(addresses,client):
    from index_hashed_compare import compare
    return compare(addresses,client,capture,'total-order')
