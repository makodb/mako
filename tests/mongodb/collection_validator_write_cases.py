"""Validation modes, bypass and every ordinary mutation path."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def operations():
    return [
        {'insert':'rows','documents':[{'_id':2,'key':-2}]},
        {'insert':'rows','documents':[{'_id':2,'key':-2},{'_id':3,'key':3}],'ordered':False},
        {'update':'rows','updates':[{'q':{'_id':0},'u':{'$set':{'key':-2}}}]},
        {'update':'rows','updates':[{'q':{'_id':1},'u':{'$set':{'key':-2}}}]},
        {'update':'rows','updates':[{'q':{'_id':1},'u':{'$set':{'key':-1}}}]},
        {'update':'rows','updates':[{'q':{'_id':1},'u':{'$set':{'tag':1}}}]},
        {'update':'rows','updates':[{'q':{'_id':0},'u':{'key':-2}}]},
        {'update':'rows','updates':[{'q':{},'u':{'$set':{'key':-2}},'multi':True}]},
        {'update':'rows','updates':[{'q':{'_id':2},'u':{'$set':{'key':-2}},'upsert':True}]},
        {'update':'rows','updates':[{'q':{'_id':0},'u':[{'$set':{'key':-2}}]}]},
        {'findAndModify':'rows','query':{'_id':0},'update':{'$set':{'key':-2}},'new':True},
        {'findAndModify':'rows','query':{'_id':1},'update':{'$set':{'key':-2}},'new':True},
        {'findAndModify':'rows','query':{'_id':2},'update':{'$set':{'key':-2}},'upsert':True,'new':True},
        {'findAndModify':'rows','query':{'_id':1},'remove':True},
    ]


def scenarios():
    for kind,level,action,bypass,index in product(['create','collMod'],[None,'strict','moderate','off'],['error','warn'],[None,False,True],range(len(operations()))):
        options={'validator':{'key':{'$gte':0}},'validationAction':action}
        if level is not None:options['validationLevel']=level
        command=operations()[index]
        if bypass is not None:command['bypassDocumentValidation']=bypass
        yield [kind,level,action,bypass,index],options,command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.collection_validator_write_probe
        for case,options,command in scenarios():
            connection.drop_database(db.name)
            seed={'insert':'rows','documents':[{'_id':0,'key':1},{'_id':1,'key':-1}],'bypassDocumentValidation':True}
            setup=[{'create':'rows',**options},seed] if case[0]=='create' else [seed,{'collMod':'rows',**options}]
            commands=setup+[command,{'find':'rows','filter':{},'sort':{'_id':1}},
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]
            row={'case':case,'request':BSON.encode(command).hex(),'trace':[]};rows.append(row)
            for request in commands:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def collection_validator_writes(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
