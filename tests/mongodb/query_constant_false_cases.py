"""Constant-false expressions retain their match node and evaluation order."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from distinct_cases import reply as raw_reply

def reply(db,command):
    result=RawBSONDocument(bytes.fromhex(raw_reply(db,command)))
    if 'cursor' in result:
        cursor=result['cursor']
        # Command-envelope field order is not part of these matcher checks.
        # Keep each user document as RawBSONDocument, preserving BSON bytes.
        return BSON.encode({'cursor':{'id':cursor['id'],'ns':cursor['ns'],
            'firstBatch':cursor['firstBatch']},'ok':result['ok']}).hex()
    return result.raw.hex()

expressions=[False,0,Int64(0),-0.0,Decimal128('0'),None,True,1,[],
    {'$eq':[1,2]}, {'$and':[False,True]}, {'$not':[True]},
    {'$cond':[True,False,True]}, {'$ifNull':[None,False]}]

def commands(expression,form):
    node={'$expr':expression}
    other={'$expr':{'$divide':[1,'$z']}}
    query=[node,{'$and':[node,{'a':1}]},{'$or':[node,{'a':1}]},
        {'$nor':[node,{'a':1}]},{'$and':[node,other]},{'$and':[other,node]},
        {'$or':[node,other]},{'$or':[other,node]}][form]
    return [
        {'find':'rows','filter':query},
        {'count':'rows','query':query},
        {'distinct':'rows','key':'a','query':query},
        {'aggregate':'rows','pipeline':[{'$match':query}],'cursor':{}},
    ]

def query_constant_false_diagnostics(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.query_constant_false;connection.drop_database(db.name)
            db.rows.insert_many([{'_id':0,'a':1,'z':0},{'_id':1,'a':2,'z':1}])
            actual=[];labels=[]
            for number,form in product(range(len(expressions)),range(4)):
                for command in commands(expressions[number],form):
                    command['hint']='absent'
                    labels.append([number,form,next(iter(command))]);actual.append(reply(db,command))
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)

def query_constant_false_evaluation(addresses,client):
    expected=None
    for address in reversed(addresses):
        with client(address) as connection:
            db=connection.query_constant_evaluation;connection.drop_database(db.name)
            db.rows.insert_many([{'_id':0,'a':1,'z':0},{'_id':1,'a':2,'z':1}])
            actual=[];labels=[]
            for number,form,hint in product(range(len(expressions)),range(8),[None,{'$natural':1}]):
                for command in commands(expressions[number],form):
                    if hint is not None:command['hint']=hint
                    labels.append([number,form,hint,next(iter(command))]);actual.append(reply(db,command))
            connection.drop_database(db.name)
            compare(actual,expected,labels);expected=actual
    return len(actual)
