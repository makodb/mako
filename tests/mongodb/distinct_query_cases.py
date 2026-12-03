"""Distinct query planning across ordinary, sparse and multikey indexes."""
from itertools import product
from bson import Decimal128, Int64, Regex
from aggregate_cases import compare
from distinct_cases import reply

layouts=[
    [{}, {'a':None,'b':0}, {'a':Int64(1),'b':1}, {'a':1.0,'b':0},
     {'a':Decimal128('1'),'b':2}, {'a':2,'b':None}, {'a':'x','b':1}, {'a':3,'b':2}],
    [{}, {'a':[],'b':0}, {'a':[None,1],'b':1}, {'a':[2,Int64(1)],'b':0},
     {'a':[[1],[2]],'b':2}, {'a':[{'b':1},{'b':2}],'b':1}, {'a':None,'b':2}],
    [{}, {'a':{},'b':0}, {'a':{'b':None},'b':1}, {'a':{'b':Int64(1)},'b':0},
     {'a':{'b':1.0},'b':2}, {'a':{'b':2},'b':1}, {'a':{'b':3},'b':2}],
    [{'a':Decimal128('1'),'b':2}, {'a':1.0,'b':0}, {'a':Int64(1),'b':1},
     {'a':None,'b':0}, {}, {'a':2,'b':None}, {'a':3,'b':2}],
]
catalogs=[[], [{'key':{'a':1},'name':'candidate'}],
    [{'key':{'a':-1},'name':'candidate'}],
    [{'key':{'a':1},'name':'candidate','sparse':True}],
    [{'key':{'a':1,'b':1},'name':'candidate'}],
    [{'key':{'b':1,'a':1},'name':'candidate'}],
    [{'key':{'a.b':1},'name':'candidate'}],
    [{'key':{'b':1,'a.b':1},'name':'candidate'}],
    [{'key':{'a':1},'name':'candidate','hidden':True}],
    [{'key':{'b':1},'name':'other'}, {'key':{'a':1},'name':'candidate'}],
]
queries=[{}, {'a':1}, {'a':None}, {'a':{'$ne':1}}, {'a':{'$ne':None}},
    {'a':{'$exists':False}}, {'a':{'$exists':True}}, {'a':{'$gte':1}},
    {'a':{'$gte':1,'$lt':3}}, {'a':{'$in':[1,2]}}, {'a':{'$in':[None,1]}},
    {'a':{'$nin':[None]}}, {'a':{'$type':'number'}}, {'a':{'$type':'array'}},
    {'a':{'$type':'object'}}, {'a':{'$size':0}}, {'a':Regex('^x')},
    {'b':1}, {'b':None}, {'b':{'$gt':0}}, {'a':{'$gte':1},'b':1},
    {'$or':[{'a':1},{'b':2}]}, {'$or':[{'a':1},{'a':2}]},
    {'$and':[{'a':{'$gte':1}},{'b':{'$ne':2}}]}, {'$expr':{'$gt':['$a',1]}},
    {'a.b':None}, {'a.b':{'$exists':False}}, {'a.b':{'$exists':True}},
    {'a.b':{'$gte':1}}, {'a':{'$elemMatch':{'b':{'$gt':0}}}}, {'$expr':False},
    {'$or':[{'a':None},{'a':2}]}, {'a':{'$in':[]}}, {'a':{'$nin':[]}},
]

def distinct_query_plans(addresses,client):
    expected=None
    labels=[]
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.distinct_query_plans;actual=[];labels=[]
            for layout,catalog in product(range(len(layouts)),range(len(catalogs))):
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id':i,**row} for i,row in enumerate(layouts[layout])])
                if catalogs[catalog]:db.command({'createIndexes':'rows','indexes':catalogs[catalog]})
                for key,hint,query in product(['a','b','a.b'],[None,'candidate',{'$natural':1},{'$natural':-1}],range(len(queries))):
                    command={'distinct':'rows','key':key,'query':queries[query]}
                    if hint is not None:command['hint']=hint
                    labels.append([layout,catalog,key,hint,query]);actual.append(reply(db,command))
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
