"""TTL threshold changes validate numeric bounds and index shape before mutation."""
from itertools import product
from bson import BSON,Decimal128,Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    amounts=[None,False,True,-1,0,1,1.5,-0.5,2147483647,Int64(2147483648),Int64(2**63-1),
             float('nan'),float('inf'),Decimal128('1'),Decimal128('1.5'),Decimal128('NaN'),'off',[],{},
             float('-inf'),-2147483648,Int64(-2147483649),Int64(-(2**63)),
             2147483647.5,-2147483648.5,Decimal128('-Infinity'),Decimal128('Infinity'),
             Decimal128('1E+6000'),Decimal128('-1E+6000'),Decimal128('2147483647.5'),
             Decimal128('-2147483648.5'),Decimal128('-0.5'),Decimal128('-0'),
             Decimal128('sNaN'),Decimal128('-NaN')]
    selections=[{'name':'candidate'},{'keyPattern':{'key':1}},{'name':'_id_'},{'name':'missing'}]
    for state,selection,amount,strict in product(['missing','empty','ordinary','ttl','compound','unique','view'],range(len(selections)),range(len(amounts)),[False,True]):
        command={'collMod':'rows','index':{**selections[selection],'expireAfterSeconds':amounts[amount]}}
        if strict:command.update(apiVersion='1',apiStrict=True)
        yield [state,selection,amount,strict],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_modify_ttl_probe
        for case,command in scenarios():
            connection.drop_database(db.name);state=case[0];setup=[]
            if state=='empty':setup=[{'create':'rows'}]
            if state in ['ordinary','ttl','compound','unique']:
                index={'key':{'key':1,'other':1} if state=='compound' else {'key':1},'name':'candidate'}
                if state=='ttl':index['expireAfterSeconds']=60
                if state=='unique':index['unique']=True
                setup=[{'insert':'rows','documents':[{'_id':0,'key':0}]},{'createIndexes':'rows','indexes':[index]}]
            if state=='view':setup=[{'create':'rows','viewOn':'base','pipeline':[]}]
            trace=[raw_command(address,db.name,request).raw.hex() for request in setup]
            trace.extend(raw_command(address,db.name,request).raw.hex() for request in [command,command,{'listIndexes':'rows','cursor':{}}])
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':trace})
        connection.drop_database(db.name)
    return rows


def index_modify_ttl(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
