"""Query validator failure diagnostics preserve BSON types and operator structure."""
from itertools import product
from bson import BSON, Decimal128, Int64, Regex
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def validators():
    return [
        {}, {'key':1}, {'key':{'$eq':1}}, {'key':{'$ne':1}}, {'key':{'$gt':1}},
        {'key':{'$gte':1}}, {'key':{'$lt':1}}, {'key':{'$lte':1}},
        {'key':{'$exists':True}}, {'key':{'$exists':False}},
        {'key':{'$type':'int'}}, {'key':{'$type':['int','string']}},
        {'key':{'$in':[1,2,'x']}}, {'key':{'$nin':[1,2,'x']}},
        {'key':{'$regex':'^a'}}, {'key':Regex('a','i')},
        {'key':{'$mod':[2,0]}}, {'key':{'$size':2}}, {'key':{'$all':[1,2]}},
        {'key':{'$elemMatch':{'$gt':0,'$lt':2}}}, {'key':{'$not':{'$gt':0}}},
        {'key':{'$bitsAllSet':[0,1]}}, {'key':{'$bitsAnySet':[0,1]}},
        {'key':{'$bitsAllClear':[0,1]}}, {'key':{'$bitsAnyClear':[0,1]}},
        {'key':{'$gte':0,'$lte':2}}, {'key':{'$gte':0},'name':{'$type':'string'}},
        {'$and':[{'key':{'$gte':0}},{'name':{'$type':'string'}}]},
        {'$or':[{'key':{'$gt':2}},{'name':{'$type':'string'}}]},
        {'$nor':[{'key':{'$gte':0}},{'name':{'$type':'string'}}]},
        {'$expr':{'$gt':['$key',2]}}, {'$expr':{'$divide':[1,'$key']}},
        {'$expr':False}, {'$expr':1}, {'key.nested':{'$gt':1}},
        {'key':{'$elemMatch':{'nested':{'$gt':1}}}},
        {'$jsonSchema':{'required':['key'],'properties':{'key':{'bsonType':'int'}}}},
    ]


def documents():
    return [{'_id':0}]+[{'_id':0,'key':value} for value in [None,False,-1,0,1,Int64(1),1.0,Decimal128('1.0'),'abc','x',[],[1,2],[None,-1],{}, {'nested':0},[{'nested':0},{'nested':2}]]]


def scenarios():
    return product(range(len(validators())),range(len(documents())))


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.collection_validator_error_probe
        for vi,di in scenarios():
            connection.drop_database(db.name)
            validator=validators()[vi];document=documents()[di]
            commands=[{'create':'rows','validator':validator},
                {'insert':'rows','documents':[document]},
                {'find':'rows','filter':{}},
                {'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]
            row={'case':[vi,di],'validator':BSON.encode(validator).hex(),'document':BSON.encode(document).hex(),'trace':[]};rows.append(row)
            for request in commands:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def collection_validator_errors(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
