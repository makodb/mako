"""Unoptimized partial-filter nesting, diagnostics and validation phases."""
from itertools import product
from bson import BSON,Regex
from bulk_write_cases import raw_command
from view_creation_cases import normalized

def filters():
    values=[{'k':{}},{'k':{'$all':[]}},{'k':{'$all':[Regex('x')]}},
        {'k':{'$not':{'$in':[]}}},{'k':{'$nin':[1]}},
        {'k':{'$nin':[Regex('x')]}},{'k':{'$nin':[1,Regex('x')]}},
        {'$nor':[{'k':{'$gt':0,'$lt':3}},{'m':1}]},
        {'k':{'$elemMatch':{'a':1,'b':2}}},{'k':{'$elemMatch':{'$gt':0,'$lt':3}}},
        {'k':{'$not':{'$gt':0,'$lt':3}}},{'$alwaysTrue':1},{'$alwaysFalse':1},
        {'k':{'$in':[Regex('x'),Regex('y')]}},
        {'k':{'$bitsAllSet':[1,2]}},{'$and':[{'k':{'$exists':False}},{'$where':'true'}]}]
    for leaf in [{'k':1},{'k':{'$gt':0,'$lt':3}},{'k':{'$not':{'$gt':0}}}]:
        values.append(leaf)
        for depth,kind in product(range(1,7),range(4)):
            predicate=leaf
            for _ in range(depth):
                children=[predicate]+([{'m':1}] if kind>=2 else [])
                predicate={'$or' if kind%2 else '$and':children}
            values.append(predicate)
    return values

def scenarios():
    return product(range(len(filters())),range(2),range(3))

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_edge_probe
        for fi,ki,oi in scenarios():
            connection.drop_database(db.name)
            spec={'key':{'k':1,'m':1} if ki else {'k':1},'name':'partial',
                **[{}, {'sparse':True}, {'expireAfterSeconds':1}][oi],
                'partialFilterExpression':filters()[fi]}
            request={'createIndexes':'rows','indexes':[spec]}
            row={'case':[fi,ki,oi],'request':BSON.encode(request).hex(),'trace':[]};rows.append(row)
            for command in [request,{'listIndexes':'rows','cursor':{}},
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]:
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows

def index_partial_edges(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
