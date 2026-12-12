"""Schema parser precedence for pairs of invalid keywords in both field orders."""
from itertools import permutations,product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def invalid_keywords():
    return [('additionalItems', None), ('additionalProperties', None), ('allOf', []), ('anyOf', []), ('bsonType', 'bad'), ('dependencies', None), ('description', 0), ('enum', []), ('exclusiveMaximum', 0), ('exclusiveMinimum', 0), ('items', 0), ('maximum', None), ('maxItems', -1), ('maxLength', -1), ('maxProperties', -1), ('minimum', None), ('minItems', -1), ('minLength', -1), ('minProperties', -1), ('multipleOf', 0), ('not', None), ('oneOf', []), ('pattern', 0), ('patternProperties', None), ('properties', None), ('required', []), ('title', 0), ('type', 'bad'), ('uniqueItems', 0), ('$ref', 0), ('$schema', 0), ('default', 0), ('definitions', 0), ('format', 0), ('id', 0), ('unknown', 0)]


def scenarios():
    for (first,second),(kind,nested) in product(permutations(range(len(invalid_keywords())),2),product(['create','find'],[False,True])):
        schema=dict(invalid_keywords()[i] for i in [first,second])
        if nested:schema={'properties':{'key':schema}}
        command={'create':'rows','validator':{'$jsonSchema':schema}} if kind=='create' else {'find':'rows','filter':{'$jsonSchema':schema}}
        yield [first,second,kind,nested],command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_precedence_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            row={'case':case,'request':BSON.encode(command).hex(),'trace':[]};rows.append(row)
            for request in [command,{'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_precedence(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
