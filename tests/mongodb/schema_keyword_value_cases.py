"""JSON Schema keyword evaluation and document-validation failure details."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64, Regex, Timestamp
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def schemas():
    return [
        {}, {'bsonType':'int'}, {'bsonType':['int','string']}, {'type':'number'},
        {'type':['string','null']}, {'type':'boolean'}, {'type':'object'}, {'type':'array'},
        {'bsonType':'number'}, {'enum':[None,1,'a',{'x':1},[1,2]]},
        {'minimum':1}, {'maximum':1}, {'minimum':1,'exclusiveMinimum':True},
        {'maximum':1,'exclusiveMaximum':True}, {'minimum':0,'maximum':2},
        {'multipleOf':2}, {'multipleOf':Decimal128('0.1')},
        {'minLength':2}, {'maxLength':2}, {'pattern':'^a'},
        {'pattern':'é'}, {'pattern':'a','minLength':2,'maxLength':3},
        {'minItems':2}, {'maxItems':2}, {'uniqueItems':True}, {'uniqueItems':False},
        {'items':{'bsonType':'int'}},
        {'items':[{'bsonType':'int'},{'bsonType':'string'}]},
        {'items':[{'bsonType':'int'}],'additionalItems':False},
        {'items':[{'bsonType':'int'}],'additionalItems':{'minimum':0}},
        {'additionalItems':False}, {'items':{},'additionalItems':False},
        {'minProperties':1}, {'maxProperties':1}, {'required':['x']},
        {'required':['y','x']}, {'properties':{'x':{'bsonType':'int'}}},
        {'properties':{'y':{'minimum':1},'x':{'bsonType':'int'}}},
        {'additionalProperties':False},
        {'properties':{'x':{}},'additionalProperties':False},
        {'properties':{'x':{}},'additionalProperties':{'bsonType':'int'}},
        {'patternProperties':{'^x':{'bsonType':'int'}}},
        {'properties':{'x':{'minimum':2}},'patternProperties':{'^x':{'bsonType':'string'}},'additionalProperties':False},
        {'dependencies':{'x':['y']}}, {'dependencies':{'x':['z','y']}},
        {'dependencies':{'x':{'required':['y'],'properties':{'y':{'bsonType':'int'}}}}},
        {'allOf':[{'bsonType':'int'},{'minimum':1}]},
        {'anyOf':[{'bsonType':'int'},{'bsonType':'string'}]},
        {'oneOf':[{'type':'number'},{'minimum':1}]},
        {'not':{'bsonType':'int'}},
        {'allOf':[{},{}]}, {'anyOf':[{},{}]}, {'oneOf':[{},{}]},
        {'title':'key title','description':'key description','bsonType':'string'},
        {'description':'requires x','required':['x'],'properties':{'x':{'description':'integer x','bsonType':'int'}}},
    ]


def documents():
    values=[None,False,True,-1,0,1,2,3,Int64(1),0.1,1.5,Decimal128('0.1'),Decimal128('NaN'),
        '', 'a','ab','abc','é','aé','😀',[],[1],[1,2],[1,'a'],[1,1.0],[1,None],
        [None,'wrong',3],[{'x':1},{'x':1}],{}, {'x':1},{'x':'a'},{'x':1,'y':2},
        {'y':1},{'x':None,'y':'a','z':0},{'xx':1,'xy':'a'},
        Binary(b'x'),Regex('a','i'),Code('x'),Timestamp(1,2)]
    return [{'_id':0}]+[{'_id':0,'key':value} for value in values]


def scenarios():
    return product(range(len(schemas())),range(len(documents())))


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_keyword_value_probe
        for si,di in scenarios():
            connection.drop_database(db.name)
            schema={'properties':{'key':schemas()[si]}}
            document=documents()[di]
            commands=[{'create':'rows','validator':{'$jsonSchema':schema}},
                {'insert':'rows','documents':[document]},
                {'insert':'query','documents':[document]},
                {'find':'query','filter':{'$jsonSchema':schema}},
                {'aggregate':'query','pipeline':[{'$match':{'$jsonSchema':schema}}],'cursor':{}}]
            row={'case':[si,di],'schema':BSON.encode(schema).hex(),'document':BSON.encode(document).hex(),'trace':[]};rows.append(row)
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_keyword_values(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
