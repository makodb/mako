"""Schema parser precedence for pairs of invalid keywords in both field orders."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized


def semantic_errors():
    from bson import Decimal128
    return [
        {'multipleOf': float('nan')}, {'multipleOf': float('inf')},
        {'multipleOf': Decimal128('NaN')}, {'multipleOf': Decimal128('Infinity')},
        {'pattern': '['}, {'exclusiveMaximum': True}, {'exclusiveMinimum': True},
        {'enum': [1, 1.0]}, {'properties': {'a': {'type': 'bad'}}},
        {'patternProperties': {'[': {'type': 'bad'}}},
        {'type': 'number', 'bsonType': 'double'},
        {'dependencies': {'a': []}},
    ]


def invalid_keywords():
    return [('description', 0), ('title', 0), ('type', 'bad'), ('bsonType', 'bad'),
            ('pattern', 0), ('maxLength', -1), ('multipleOf', 0), ('maximum', None),
            ('minimum', None), ('items', 0), ('properties', None),
            ('dependencies', None), ('allOf', []), ('enum', []), ('unknown', 0)]


def scenarios():
    for edge_id, edge in enumerate(semantic_errors()):
        for keyword_id, (key, value) in enumerate(invalid_keywords()):
            if key in edge:continue
            for reverse, kind, nested in product([False, True], ['create', 'find'], [False, True]):
                schema = {key: value, **edge} if reverse else {**edge, key: value}
                if nested:schema = {'properties': {'key': schema}}
                command = {'create': 'rows', 'validator': {'$jsonSchema': schema}} if kind == 'create' else {'find': 'rows', 'filter': {'$jsonSchema': schema}}
                yield [edge_id, keyword_id, reverse, kind, nested], command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_semantic_precedence_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            row={'case':case,'request':BSON.encode(command).hex(),'trace':[]};rows.append(row)
            for request in [command,{'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]:row['trace'].append(raw_command(address,db.name,request).raw.hex())
        connection.drop_database(db.name)
    return rows


def schema_semantic_precedence(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
