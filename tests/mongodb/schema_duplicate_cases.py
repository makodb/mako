"""Raw BSON schemas with duplicate recognized and unsupported keywords."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_cases import normalized as normalize_replies


def keyword_values():
    return [('additionalItems', True, None), ('additionalProperties', True, None),
            ('allOf', [{}], []), ('anyOf', [{}], []), ('bsonType', 'object', 'bad'),
            ('dependencies', {'a': ['b']}, None), ('description', 'text', 0),
            ('enum', [1], []), ('exclusiveMaximum', True, 0),
            ('exclusiveMinimum', True, 0), ('items', {}, 0),
            ('maximum', 10, None), ('maxItems', 10, -1), ('maxLength', 10, -1),
            ('maxProperties', 10, -1), ('minimum', 0, None), ('minItems', 0, -1),
            ('minLength', 0, -1), ('minProperties', 0, -1), ('multipleOf', 2, 0),
            ('not', {}, None), ('oneOf', [{}], []), ('pattern', 'x', 0),
            ('patternProperties', {'x': {}}, None), ('properties', {'a': {}}, None),
            ('required', ['a'], []), ('title', 'text', 0), ('type', 'object', 'bad'),
            ('uniqueItems', True, 0), ('$ref', 'x', 0), ('$schema', 'x', 0),
            ('default', 'x', 0), ('definitions', {}, 0), ('format', 'x', 0),
            ('id', 'x', 0), ('unknown', 'x', 0)]


def raw_document(pairs):
    from struct import pack
    from bson.raw_bson import RawBSONDocument
    body = b''.join(BSON.encode({key: value})[4:-1] for key, value in pairs)
    return RawBSONDocument(pack('<i', len(body) + 5) + body + b'\0')


def basic_scenarios():
    for keyword_id, (key, valid, invalid) in enumerate(keyword_values()):
        for first, second, kind, nested in product([False, True], [False, True], ['create', 'find'], [False, True]):
            values = [valid, invalid]
            pairs = [(key, values[first]), (key, values[second])]
            if key == 'exclusiveMaximum':pairs.append(('maximum', 10))
            if key == 'exclusiveMinimum':pairs.append(('minimum', 0))
            schema = raw_document(pairs)
            if nested:schema = {'properties': {'key': schema}}
            command = {'create': 'rows', 'validator': {'$jsonSchema': schema}} if kind == 'create' else {'find': 'rows', 'filter': {'$jsonSchema': schema}}
            yield [keyword_id, first, second, kind, nested], command


def scenarios():
    for case, command in basic_scenarios():
        yield ['basic', *case], command
    for keyword_id, (key, valid, _) in enumerate(keyword_values()[:29]):
        for other in ['unknown', 'description']:
            if other == key:continue
            for position, kind, nested in product(range(3), ['create', 'find'], [False, True]):
                pairs = [(key, valid), (key, valid)]
                pairs.insert(position, (other, 0))
                if key == 'exclusiveMaximum':pairs.append(('maximum', 10))
                if key == 'exclusiveMinimum':pairs.append(('minimum', 0))
                schema = raw_document(pairs)
                if nested:schema = {'properties': {'key': schema}}
                command = {'create': 'rows', 'validator': {'$jsonSchema': schema}} if kind == 'create' else {'find': 'rows', 'filter': {'$jsonSchema': schema}}
                yield ['mixed', keyword_id, other, position, kind, nested], command


def capture(address,client,rows=None):
    if rows is None:rows=[]
    with client(address) as connection:
        db=connection.schema_duplicate_probe
        for case,command in scenarios():
            connection.drop_database(db.name)
            row={'case':case,'request':BSON.encode(command).hex(),'trace':[]};rows.append(row)
            for request in [command,{'listCollections':1,'filter':{'name':'rows'},'cursor':{}}]:
                try:row['trace'].append(raw_command(address,db.name,request).raw.hex())
                except (AssertionError, OSError) as error:
                    row['trace'].append({'transport_exception':type(error).__name__,'message':str(error)})
        connection.drop_database(db.name)
    return rows


def normalized(rows):
    return [[normalize_replies([{'trace':[value]}])[0][0] if isinstance(value,str) else value
             for value in row['trace']] for row in rows]


def schema_duplicates(addresses,client):
    expected=None
    for address in reversed(addresses):
        rows=capture(address,client);actual=normalized(rows)
        if expected is not None:
            differences=[row['case'] for row,a,e in zip(rows,actual,expected,strict=True) if a!=e]
            assert not differences,(len(differences),differences[:20])
        expected=actual
    return len(expected)
