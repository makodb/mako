"""Partial-index option validation, catalog normalization and creation effects."""
from itertools import product
from bson import BSON, Regex
from bulk_write_cases import raw_command
from view_creation_cases import normalized

MISSING=object()


def filters():
    return [MISSING,None,False,0,'x',[],{},
        {'k':1},{'k':None},{'k':{'$eq':1}},{'k':{'$gt':0}},
        {'k':{'$gte':0,'$lt':3}},{'k':{'$exists':True}},{'k':{'$exists':False}},
        {'k':{'$type':'number'}},{'k':{'$type':['int','string']}},
        {'k':{'$in':[1,2]}},{'k':{'$in':[]}},{'k':{'$in':[Regex('x')]}},
        {'k':Regex('x')},{'k':{'$regex':'x'}},{'k':{'$ne':1}},
        {'k':{'$nin':[1,2]}},{'k':{'$not':{'$gt':0}}},
        {'k':{'$elemMatch':{'$gt':0}}},{'k':{'$all':[1,2]}},
        {'k':{'$mod':[2,0]}},{'k':{'$size':1}},
        {'$and':[{'k':{'$gt':0}},{'k':{'$lt':3}}]},
        {'$or':[{'k':1},{'k':2}]},{'$nor':[{'k':1}]},
        {'$expr':{'$gt':['$k',0]}},{'$jsonSchema':{}},
        {'$where':'true'},{'$text':{'$search':'x'}},
        {'a.b':{'$exists':True}},{'k':{'a':1}},
        {'$and':[]},{'k':{'$unknown':1}}]


def scenarios():
    return product(range(len(filters())),range(3),range(8),[False,True])


def capture(address,client,rows=None):
    if rows is None:rows=[]
    patterns=[{'k':1},{'k':1,'m':-1},{'_id':1},{'k':'hashed'}]
    options=[{}, {'unique':True}, {'sparse':True}, {'sparse':False},
        {'expireAfterSeconds':1}, {'hidden':True}, {'collation':{'locale':'simple'}}, {'v':1}]
    with client(address) as connection:
        db=connection.index_partial_option_probe
        for fi,ki,oi,present in scenarios():
            connection.drop_database(db.name)
            spec={'key':patterns[ki],'name':'_id_' if ki==2 else 'partial',**options[oi]}
            predicate=filters()[fi]
            if predicate is not MISSING:spec['partialFilterExpression']=predicate
            request={'createIndexes':'rows','indexes':[spec]}
            row={'case':[fi,ki,oi,present],'request':BSON.encode(request).hex(),'trace':[]};rows.append(row)
            commands=[]
            if present:commands.append({'insert':'rows','documents':[{'_id':0,'k':0},{'_id':1,'k':1,'m':'a'},{'_id':2,'k':2,'m':'b'}]})
            commands.extend([request,{'listIndexes':'rows','cursor':{}},{'find':'rows','sort':{'_id':1}},
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}])
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def index_partial_options(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
