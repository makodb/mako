"""Validation precedence and atomic catalog changes across create and collMod."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from collection_validator_capture import normalized as normalize_capture

def normalized(rows):
    return normalize_capture(rows, 'collection_validator_phase_probe.rows')


def options(kind):
    valid={'key':{'$gte':0}};bad={'$unknown':1}
    common=[
        {'validator':valid,'validationLevel':'bad'},
        {'validator':bad,'validationLevel':'off'},
        {'validator':bad,'validationAction':'warn'},
        {'validator':bad,'validationLevel':'strict'},
        {'validator':{},'validationLevel':'moderate','validationAction':'warn'},
        {'validator':None,'validationLevel':None,'validationAction':None},
        {'validator':bad,'writeConcern':{'w':'majority','j':'bad'}},
        {'validator':bad,'maxTimeMS':'bad'},
        {'validator':valid,'viewOn':'base'},
        {'validator':valid,'pipeline':[]},
        {'validationLevel':'off','viewOn':'base'},
        {'validationAction':'warn','viewOn':'base'},
        {'validator':{'$expr':{'$divide':[1,0]}},'validationLevel':'off'},
        {'validator':{'$expr':{'$divide':[1,0]}},'validationAction':'warn'},
    ]
    if kind=='collMod':
        common += [
            {'index':{'name':'candidate','hidden':True},'validator':valid},
            {'index':{'name':'candidate','hidden':True},'validator':bad},
            {'index':{'name':'candidate','expireAfterSeconds':-1},'validator':valid},
            {'index':{'name':'candidate','unique':True},'validator':bad},
            {'index':{'name':'candidate','unique':True},'validator':valid,'dryRun':True},
            {'validator':valid,'dryRun':True},
        ]
    return common


def scenarios():
    for kind in ['create','collMod']:
        for state,strict,reverse,index in product(['missing','plain','validated','view'],[False,True],[False,True],range(len(options(kind)))):
            fields=list(options(kind)[index].items())
            if reverse:fields.reverse()
            command={kind:'rows',**dict(fields)}
            if strict:command.update(apiVersion='1',apiStrict=True)
            yield [kind,state,strict,reverse,index],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.collection_validator_phase_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            state=case[1];setup=[]
            if state in ['plain','validated']:
                options={'validator':{'key':{'$gt':0}},'validationLevel':'moderate','validationAction':'warn'} if state=='validated' else {}
                setup=[{'create':'rows',**options},
                    {'insert':'rows','documents':[{'_id':0,'key':1}]},
                    {'createIndexes':'rows','indexes':[{'key':{'key':1},'name':'candidate'}]}]
            elif state=='view':setup=[{'create':'rows','viewOn':'base','pipeline':[]}]
            commands=setup+[command,
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}},
                {'listIndexes':'rows'},
                {'insert':'rows','documents':[{'_id':1,'key':-1}]}]
            row={'case':case,'request':BSON.encode(command).hex(),'setup':len(setup),'trace':[]};rows.append(row)
            for request in commands:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def collection_validator_phases(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
