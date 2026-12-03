"""Pending exact hint diagnostics. Unregistered until every case passes.

Keep typed BSON fixtures intact; relaxed Extended JSON loses integer widths and
out-of-range date representations needed by the diagnostic formatter.
"""
from itertools import product
from bson import Binary,Code,Decimal128,Int64,MaxKey,MinKey,ObjectId,Regex,Timestamp
from bson.datetime_ms import DatetimeMS
from pymongo.errors import OperationFailure
from aggregate_cases import compare
queries=[{}, {'a':1}, {'b':2,'a':None}, {'a':{'$gte':1,'$lt':5}},
         {'$and':[{'b':2},{'a':1},{'a':1}]}, {'$or':[{'a':1},{'a':2}]},
         {'a':{'$in':[3,None,1,1]}}, {'$nor':[{'a':1},{'b':{'$exists':True}}]},
         {'a':{'$not':{'$gt':2}}}, {'a':{'$elemMatch':{'b':1,'c':{'$ne':None}}}},
         {'a':{'$elemMatch':{'$gt':1,'$lte':4}}}, {'a':Regex('ab','im')},
         {'$expr':{'$gt':['$a',1]}}, {'$expr':True}, {'a':[1,2]}, {'a':{'x':1}}]
projections=[{}, {'_id':1,'a':1}, {'_id':0,'a':1}, {'r':{'$add':['$a',1]}}]
values=[None,False,True,0,Int64(1),2147483647,Int64(9223372036854775807),0.0,-0.0,1.0,1.0000001,
        1e-10,1e30,float('inf'),float('-inf'),float('nan'),Decimal128('1.20'),Decimal128('NaN'),Decimal128('Infinity'),
        '', 'text', 'a"b\\c\nd\r\te\x00f', 'café你', 'x'*80, 'x'*256, 'x'*1000, [],[1,2],[None,'a',{'x':1}],
        {}, {'a':1,'b':[2,3]}, {'a b':1,'a"b':2,'é':3}, {'a':{'b':{'c':1}}},
        Binary(b'\x00\xff\x01'),Binary(bytes(range(16)),4),Binary(bytes(range(80))),Binary(b'abc',128),
        ObjectId('0123456789abcdef01234567'),Timestamp(123,4),DatetimeMS(0),DatetimeMS(-1),DatetimeMS(253402300800000),
        MinKey(),MaxKey(),Regex('a/b','im'),Regex('a\nb','s'),Code('x+1'),Code('x+1',{'x':1})]
predicates=[{'$exists':False},{'$type':['number','string','null']},{'$type':'array'},
            {'$mod':[3,1]},{'$size':2},{'$bitsAllSet':[0,3,4]},{'$bitsAllClear':5},
            {'$bitsAnySet':Binary(b'\x81')},{'$bitsAnyClear':[1,2]},
            {'$in':[]},{'$in':[2]},{'$nin':[None]},{'$nin':[]},
            {'$in':[Regex('a','i'),1,Regex('b','m')]},{'$all':[3,1,3]},
            {'$all':[]},{'$not':{'$gt':1,'$lt':5}}, {'$not':{'$regex':'x','$options':'i'}}]

def hint_diagnostics(addresses, client):
    commands=[]
    for kind,q,batch,projection in product(['find','aggregate','count'],range(len(queries)),[0,1,101],range(len(projections))):
        if kind=='count' and (batch!=101 or projection):continue
        if kind=='find':
            command={'find':'rows','filter':queries[q],'projection':projections[projection], 'sort':{'a':1},'batchSize':batch,'hint':'absent','skip':2,'limit':7}
        elif kind=='aggregate':
            pipeline=[{'$match':queries[q]},{'$sort':{'a':1}},{'$skip':2},{'$limit':7}]
            if projections[projection]:pipeline.append({'$project':projections[projection]})
            command={'aggregate':'rows','pipeline':pipeline,'cursor':{'batchSize':batch},'hint':'absent'}
        else:command={'count':'rows','query':queries[q],'skip':2,'limit':7,'hint':'absent'}
        commands.append((['tree',kind,q,batch,projection],command))
    for group,items in [('value',[{'a':{'$eq':value}} for value in values]),('operator',[{'a':value} for value in predicates])]:
        for number,query in enumerate(items):commands.append(([group,number],{'find':'rows','filter':query,'hint':'absent'}))
    for number,fields in enumerate([{},{'batchSize':0},{'batchSize':1},{'limit':0},{'limit':1},{'skip':0},{'skip':1}, {'singleBatch':True},{'allowDiskUse':False},{'collation':{'locale':'simple'}}, {'projection':{'a':'$b','r':{'$add':[1,2]}}},{'sort':{'a':-1}}]):
        commands.append((['option',number],{'find':'rows','hint':'absent',**fields}))
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.hint_diagnostics;connection.drop_database(db.name)
            db.rows.insert_one({'_id':1,'a':2,'b':2});actual=[]
            for case,command in commands:
                try:result={'unexpected_success':db.command(command)}
                except OperationFailure as error:
                    result={'code':error.code,'codeName':error.details.get('codeName'),'errmsg':error.details.get('errmsg')}
                actual.append(result)
            connection.drop_database(db.name)
            compare(actual,expected,[case for case,_ in commands]);expected=actual
    return len(commands)
