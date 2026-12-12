"""Schema filters across reads, writes, nested match contexts, and catalog users."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def schemas():
    return [{}, {'bsonType':'object'}, {'bsonType':'string'}, {'required':['k']},
        {'properties':{'k':{'bsonType':'int','minimum':1}}},
        {'properties':{'k':{'enum':[None,1,'a']}}},
        {'properties':{'k':{'items':{'bsonType':'int'},'uniqueItems':True}}},
        {'properties':{'k':{'anyOf':[{'type':'number'},{'type':'string'}]}}},
        {'allOf':[{'required':['k']},{'properties':{'k':{'not':{'bsonType':'null'}}}}]},
        {'additionalProperties':False}, {'patternProperties':{'^k':{'bsonType':'int'}}},
        {'properties':{'k':{'dependencies':{'x':['y']}}}}]


def scenarios():
    return product(range(len(schemas())),['find','count','distinct','aggregate','delete','update','findModify','project','facet','elemMatch','pull','arrayFilters','partialIndex','view','hint'],['plain','and','nor'])


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_keyword_context_probe
        for si,kind,logic in scenarios():
            connection.drop_database(db.name)
            documents=[{'_id':0}, {'_id':1,'k':None}, {'_id':2,'k':0}, {'_id':3,'k':2},
                {'_id':4,'k':'a'}, {'_id':5,'k':[1,2]}, {'_id':6,'k':{'x':1}},
                {'_id':7,'k':{'x':1,'y':2}}, {'_id':8,'k':[1,'a']},
                {'_id':9,'a':[{'k':0},{'k':2},{'k':'a'}]}]
            predicate={'$jsonSchema':schemas()[si]}
            if logic=='and':predicate={'$and':[predicate,{'_id':{'$gte':0}}]}
            if logic=='nor':predicate={'$nor':[predicate]}
            if kind=='find':request={'find':'rows','filter':predicate,'sort':{'_id':1}}
            elif kind=='count':request={'count':'rows','query':predicate}
            elif kind=='distinct':request={'distinct':'rows','key':'_id','query':predicate}
            elif kind=='aggregate':request={'aggregate':'rows','pipeline':[{'$match':predicate},{'$sort':{'_id':1}}],'cursor':{}}
            elif kind=='delete':request={'delete':'rows','deletes':[{'q':predicate,'limit':0}]}
            elif kind=='update':request={'update':'rows','updates':[{'q':predicate,'u':{'$set':{'matched':True}},'multi':True}]}
            elif kind=='findModify':request={'findAndModify':'rows','query':predicate,'sort':{'_id':1},'update':{'$set':{'matched':True}},'new':True}
            elif kind=='project':request={'aggregate':'rows','pipeline':[{'$project':{'k':1}},{'$match':predicate},{'$sort':{'_id':1}}],'cursor':{}}
            elif kind=='facet':request={'aggregate':'rows','pipeline':[{'$facet':{'found':[{'$match':predicate},{'$sort':{'_id':1}}]}}],'cursor':{}}
            elif kind=='elemMatch':request={'find':'rows','filter':{'a':{'$elemMatch':predicate}},'sort':{'_id':1}}
            elif kind=='pull':request={'update':'rows','updates':[{'q':{},'u':{'$pull':{'a':predicate}},'multi':True}]}
            elif kind=='arrayFilters':request={'update':'rows','updates':[{'q':{'_id':9},'u':{'$set':{'a.$[x].matched':True}},'arrayFilters':[{'$and':[{'x':{'$exists':True}},predicate]}]}]}
            elif kind=='partialIndex':request={'createIndexes':'rows','indexes':[{'key':{'k':1},'name':'schema_partial','partialFilterExpression':predicate}]}
            elif kind=='view':request={'create':'filtered','viewOn':'rows','pipeline':[{'$match':predicate}]}
            else:request={'find':'rows','filter':predicate,'sort':{'_id':1},'hint':'_id_'}
            commands=[{'insert':'rows','documents':documents},request]
            if kind=='view':commands.append({'find':'filtered','sort':{'_id':1}})
            commands.append({'find':'rows','sort':{'_id':1}})
            row={'case':[si,kind,logic],'request':BSON.encode(request).hex(),'trace':[]};rows.append(row)
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_keyword_contexts(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
