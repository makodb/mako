"""collMod index option parsing and namespace validation have distinct phases."""
from itertools import product
from bson import BSON,Decimal128,Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    values=[-1,-0.0,0.5,float('nan'),float('inf'),float('-inf'),Int64(-(2**63)),Int64(2**63-1),
            Decimal128('0'),Decimal128('-0'),Decimal128('0.5'),Decimal128('NaN'),Decimal128('Infinity')]
    for state,value,strict in product(['missing','ready','view'],range(len(values)),[False,True]):
        command={'collMod':'rows','index':{'name':'candidate','hidden':values[value]}}
        if strict:command.update(apiVersion='1',apiStrict=True)
        yield [state,'number',value,strict],command
    indices=[{'name':'candidate','hidden':True},{'name':'candidate','hidden':'bad'},
             {'name':1,'hidden':True},{'keyPattern':[],'hidden':True},
             {'name':'candidate','hidden':True,'unknown':1}]
    extras=[('viewOn',1),('viewOn',''),('viewOn','base'),('pipeline',1),('pipeline',[]),
            ('unknown',True),('writeConcern',1),('writeConcern',{'w':-1}),('maxTimeMS','bad'),('lsid',1)]
    for state,index,extra,first in product(['missing','ready','view'],range(len(indices)),range(len(extras)),[False,True]):
        key,value=extras[extra]
        fields=[('index',indices[index]),(key,value)]
        if first:fields.reverse()
        yield [state,'phase',index,extra,first],{'collMod':'rows',**dict(fields)}


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_modify_phase_probe
        for case,command in scenarios():
            connection.drop_database(db.name);setup=[]
            if case[0]=='ready':setup=[{'insert':'rows','documents':[{'_id':0,'key':0}]},{'createIndexes':'rows','indexes':[{'key':{'key':1},'name':'candidate'}]}]
            if case[0]=='view':setup=[{'create':'rows','viewOn':'base','pipeline':[]}]
            trace=[raw_command(address,db.name,request).raw.hex() for request in setup]
            trace.extend(raw_command(address,db.name,request).raw.hex() for request in [command,{'listIndexes':'rows','cursor':{}}])
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':trace})
        connection.drop_database(db.name)
    return rows


def index_modify_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
