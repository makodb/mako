"""Collection validation option parsing, catalog state and write admission."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64
from bulk_write_cases import raw_command
from collection_validator_capture import normalized as normalize_capture

def normalized(rows):
    return normalize_capture(rows, 'collection_validator_option_probe.rows')


def options():
    common=[None,False,True,0,Int64(1),0.5,Decimal128('NaN'),'bad',[],{},Binary(b'x'),Code('true')]
    validators=common+[
        {'key':{'$gte':0}}, {'key':{'$exists':True}}, {'key':{'$type':'int'}},
        {'$and':[{'key':{'$gte':0}},{'name':{'$type':'string'}}]},
        {'$expr':{'$gt':['$key',0]}}, {'$unknown':1}, {'$where':'true'},
        {'$text':{'$search':'word'}}, {'key':{'$near':[0,0]}},
        {'$expr':{'$function':{'body':'function(){return true;}','args':[],'lang':'js'}}},
        {'$jsonSchema':{'required':['key'],'properties':{'key':{'bsonType':'int'}}}},
        {'$jsonSchema':{}}, {'$jsonSchema':{'bsonType':'bad'}}]
    for field,values in [('validator',validators),
                         ('validationLevel',common+['off','strict','moderate','constraint','']),
                         ('validationAction',common+['error','warn','errorAndLog',''])]:
        for index,value in enumerate(values):yield field,index,value


def scenarios():
    for state,kind,strict,option in product(['missing','empty','rows','view'],['create','collMod'],[False,True],list(options())):
        field,index,value=option
        command={kind:'rows',field:value}
        if strict:command.update(apiVersion='1',apiStrict=True)
        yield [state,kind,strict,field,index],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.collection_validator_option_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            state=case[0];setup=[]
            if state=='empty':setup=[{'create':'rows'}]
            elif state=='rows':setup=[{'insert':'rows','documents':[{'_id':0,'key':1},{'_id':1,'key':-1}]}]
            elif state=='view':setup=[{'create':'rows','viewOn':'base','pipeline':[]}]
            commands=setup+[command,command,
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}},
                {'insert':'rows','documents':[{'_id':9,'key':-2}]},
                {'update':'rows','updates':[{'q':{'_id':0},'u':{'$set':{'key':-3}}}]},
                {'find':'rows','filter':{},'sort':{'_id':1}}]
            row={'case':case,'request':BSON.encode(command).hex(),'setup':len(setup),'trace':[]};rows.append(row)
            for request in commands:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def collection_validator_options(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
