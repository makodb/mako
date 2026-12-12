"""Partial-filter identity, reuse and conflicts preserve the existing catalog."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized

MISSING=object()

def filters():
    return [MISSING,{}, {'k':1},{'k':{'$eq':1}},{'k':1.0},{'k':2},{'m':1},
        {'$and':[{'k':{'$gt':0}},{'m':{'$lt':3}}]},
        {'$and':[{'m':{'$lt':3}},{'k':{'$gt':0}}]},
        {'$or':[{'k':1},{'k':2}]},{'k':{'$in':[1,2]}},
        {'k':{'$in':[2,1]}},{'k':{'$in':[]}}]

def scenarios():
    return product(range(len(filters())),range(len(filters())),[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_conflict_probe
        for first,second,same_name in scenarios():
            connection.drop_database(db.name)
            row={'case':[first,second,same_name],'requests':[],'trace':[]};rows.append(row)
            commands=[{'insert':'rows','documents':[{'_id':0,'k':0,'m':0},{'_id':1,'k':1,'m':1},{'_id':2,'k':2,'m':2}]}]
            for name,fi in [('first',first),('first' if same_name else 'second',second)]:
                spec={'key':{'k':1},'name':name};predicate=filters()[fi]
                if predicate is not MISSING:spec['partialFilterExpression']=predicate
                commands.extend([{'createIndexes':'rows','indexes':[spec]}, {'listIndexes':'rows','cursor':{}},
                    {'find':'rows','filter':{},'sort':{'_id':1}}])
            for request in commands:
                row['requests'].append(BSON.encode(request).hex())
                row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows

def index_partial_conflicts(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
