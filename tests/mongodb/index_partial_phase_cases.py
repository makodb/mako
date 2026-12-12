"""Partial-filter validation order across collection state and TTL options."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_cases import normalized

def scenarios():
    return product(range(5),range(16),range(3),['missing','empty','populated','view'],[False,True])

def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_partial_phase_probe
        for fi,ti,ki,state,sparse in scenarios():
            connection.drop_database(db.name)
            spec={'key':[{'k':1},{'k':1,'m':1},{'_id':1}][ki],
                'name':'_id_' if ki==2 else 'partial',
                'expireAfterSeconds':[1,-1,'bad',None,1.9,Decimal128('1.5'),Int64(2147483647),2147483648,
                    -0.5,float('-inf'),float('inf'),float('nan'),Decimal128('NaN'),{},[],True][ti],
                'partialFilterExpression':[{'k':1},{'k':{'$exists':False}},
                    {'$expr':True},None,{'k':{'$unknown':1}}][fi], 'sparse':sparse}
            request={'createIndexes':'rows','indexes':[spec]}
            row={'case':[fi,ti,ki,state,sparse],'requests':[],'trace':[]};rows.append(row)
            commands=[]
            if state=='empty':commands.append({'create':'rows'})
            elif state=='populated':commands.append({'insert':'rows','documents':[{'_id':0,'k':0,'m':0}]})
            elif state=='view':commands.extend([{'create':'base'},{'create':'rows','viewOn':'base','pipeline':[]}])
            commands.extend([request,{'listIndexes':'rows','cursor':{}},
                {'find':'rows','sort':{'_id':1}}, {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}])
            for command in commands:
                row['requests'].append(BSON.encode(command).hex())
                row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows

def index_partial_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
