"""Schema composition, numeric boundaries, object equality, and diagnostic annotations."""
from itertools import product
from bson import BSON, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def schemas():
    values=[]
    for field in ['minimum','maximum','multipleOf']:
        for bound in [0.1,0.3,Int64(2**53+1),Decimal128('0.1'),Decimal128('NaN'),float('inf')]:
            values.append({'properties':{'k':{field:bound}}})
    values += [
        {'properties':{'k':{'enum':[{'a':1,'b':2}]}}},
        {'properties':{'k':{'uniqueItems':True}}},
        {'properties':{'k':{'items':[{'bsonType':'int'}],'additionalItems':{'bsonType':'string','minLength':2}}}},
        {'properties':{'k':{'items':{'title':'item title','description':'item description','bsonType':'int'}}}},
        {'properties':{'k':{'items':[{'title':'first','bsonType':'int'},{'description':'second','bsonType':'string'}]}}},
        {'title':'root title','description':'root description','required':['k'],'properties':{'k':{'bsonType':'int'}}},
        {'properties':{'k':{'oneOf':[{'title':'integer','bsonType':'int'},{'description':'string','bsonType':'string'}]}}},
        {'properties':{'k':{'not':{'description':'integer','bsonType':'int'}}}},
        {'properties':{'k':{'dependencies':{'a':{'title':'dependency','required':['b']}}}}},
        {'properties':{'k':{'additionalProperties':{'title':'additional','bsonType':'int'}}}},
        {'properties':{'k':{'patternProperties':{'a':{'title':'pattern','bsonType':'int'}}}}},
        {'properties':{'k':{'minProperties':3,'required':['c','a'],'properties':{'b':{'bsonType':'string'}},'additionalProperties':False}}},
        {'properties':{'k':{'minItems':3,'uniqueItems':True,'items':[{'bsonType':'string'}],'additionalItems':False}}},
        {'properties':{'k':{'pattern':'^z','maxLength':2,'minLength':4}}},
        {'properties':{'k':{'bsonType':'string','minimum':3,'enum':[1],'allOf':[{'maximum':0},{'not':{'bsonType':'null'}}]}}},
        {'properties':{'k':{'patternProperties':{'^a':{'bsonType':'int'},'b$':{'bsonType':'string'}},'additionalProperties':False}}},
        {'allOf':[{'required':['k']},{'properties':{'k':{'bsonType':'int'}}}]},
        {'anyOf':[{'required':['absent']},{'bsonType':'string'}]},
        {'oneOf':[{},{}]}, {'not':{}},
    ]
    return values


def documents():
    values=[None,True,-1,0,1,2,3,0.1,0.3,0.30000000000000004,Int64(2**53+1),
        Decimal128('0.3'),Decimal128('NaN'),float('nan'),float('inf'),float('-inf'),
        '', 'a','abc','é','😀',[],[1],[1,1.0],[1,'a'],[None,0,'a'],
        [{'a':1,'b':2},{'b':2,'a':1}],{}, {'a':1,'b':2},{'b':2,'a':1},
        {'ab':1,'a':'x','b':False},{'a':0},{'a':'x','b':0,'c':2}]
    return [{'_id':0}]+[{'_id':0,'k':value} for value in values]


def scenarios():return product(range(len(schemas())),range(len(documents())))


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_keyword_edge_probe
        for si,di in scenarios():
            connection.drop_database(db.name);schema=schemas()[si];document=documents()[di]
            commands=[{'create':'rows','validator':{'$jsonSchema':schema}},
                {'insert':'rows','documents':[document]}, {'insert':'query','documents':[document]},
                {'find':'query','filter':{'$jsonSchema':schema}}]
            row={'case':[si,di],'schema':BSON.encode(schema).hex(),'document':BSON.encode(document).hex(),'trace':[]};rows.append(row)
            for command in commands:row['trace'].append(raw_command(address,db.name,command).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_keyword_edges(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
