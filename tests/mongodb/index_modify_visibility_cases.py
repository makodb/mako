"""Index visibility changes retain catalog types, validation order and plan eligibility."""
from itertools import product
from bson import BSON,Int64
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized


def scenarios():
    selections=[{}, {'name':'candidate'}, {'keyPattern':{'key':1}}, {'name':'_id_'},
                {'keyPattern':{'_id':1}}, {'name':'missing'}, {'keyPattern':{'missing':1}},
                {'name':'candidate','keyPattern':{'key':1}}, {'name':None}, {'name':1},
                {'keyPattern':None}, {'keyPattern':[]}, {'name':''}]
    values=[False,True,None,0,1,Int64(1),'true',[],{}]
    for state,selection,value,strict in product(['missing','empty','ready','hidden','view'],range(len(selections)),range(len(values)),[False,True]):
        options={**selections[selection],'hidden':values[value]}
        command={'collMod':'rows','index':options}
        if strict:command.update(apiVersion='1',apiStrict=True)
        yield [state,selection,value,strict],command
    for state,options in product(['missing','empty','ready','hidden','view'],[None,False,0,'candidate',[],{}, {'name':'candidate'}, {'hidden':True}, {'name':'candidate','unknown':True}]):
        yield [state,'envelope',str(options)],{'collMod':'rows','index':options}


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.index_modify_visibility_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            state=case[0];setup=[]
            if state=='empty':setup.append({'create':'rows'})
            if state in ['ready','hidden']:
                setup.extend([{'insert':'rows','documents':[{'_id':0,'key':0},{'_id':1,'key':1}]},
                              {'createIndexes':'rows','indexes':[{'key':{'key':1},'name':'candidate',**({'hidden':True} if state=='hidden' else {})}]}])
            if state=='view':setup.append({'create':'rows','viewOn':'base','pipeline':[]})
            trace=[raw_command(address,db.name,request).raw.hex() for request in setup]
            trace.extend(raw_command(address,db.name,request).raw.hex() for request in [command,command,
                {'listIndexes':'rows','cursor':{}},
                {'find':'rows','filter':{'key':{'$gte':0}},'hint':'candidate','sort':{'_id':1}}])
            rows.append({'case':case,'request':BSON.encode(command).hex(),'trace':trace})
        connection.drop_database(db.name)
    return rows


def index_modify_visibility(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
