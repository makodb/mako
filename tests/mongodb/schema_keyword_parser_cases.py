"""JSON Schema keyword type checking and parser precedence."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def schemas():
    common=[None,False,True,0,Int64(1),0.5,Decimal128('NaN'),'bad',[],{},Binary(b'x'),Code('true')]
    keywords=['additionalItems','additionalProperties','allOf','anyOf','bsonType','dependencies',
        'description','enum','exclusiveMaximum','exclusiveMinimum','items','maximum','maxItems',
        'maxLength','maxProperties','minimum','minItems','minLength','minProperties','multipleOf',
        'not','oneOf','pattern','patternProperties','properties','required','title','type','uniqueItems',
        '$ref','$schema','default','definitions','format','id','unknown']
    for keyword,value in product(keywords,common):yield {keyword:value}
    yield from [
        {'bsonType':['int','int']},{'bsonType':[]},{'bsonType':16},{'bsonType':['int',16]},
        {'type':'integer'},{'type':'int'},{'type':['number','number']},{'type':['number',None]},
        {'bsonType':'int','type':'number'},{'required':['x','x']},{'required':['x',1]},
        {'enum':[1,1.0]},{'enum':[]},{'items':[{},False]},{'properties':{'x':False}},
        {'patternProperties':{'[':{}}},{'pattern':'['},{'pattern':'a\x00b'},
        {'minimum':None,'exclusiveMinimum':True},{'exclusiveMinimum':True},
        {'maximum':0,'exclusiveMaximum':1},{'multipleOf':0},{'multipleOf':-1},
        {'minLength':-1},{'maxItems':2.5},{'maxProperties':Int64(2**40)},
        {'dependencies':{'x':[]}},{'dependencies':{'x':['x']}},{'dependencies':{'x':['y','y']}},
        {'dependencies':{'x':False}},{'allOf':[{}]},{'not':{}},
        {'title':'t','description':'d','required':[]},
    ]


def scenarios():
    values=list(schemas())
    for kind,strict,index in product(['create','find'],[False,True],range(len(values))):
        schema=values[index]
        command={'create':'rows','validator':{'$jsonSchema':schema}} if kind=='create' else {'find':'rows','filter':{'$jsonSchema':schema}}
        if strict:command.update(apiVersion='1',apiStrict=True)
        yield [kind,strict,index],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_keyword_parser_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            row={'case':case,'request':BSON.encode(command).hex(),'trace':[]};rows.append(row)
            for request in [command,{'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]:
                row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_keyword_parsers(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
