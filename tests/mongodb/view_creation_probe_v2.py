"""View creation validation, catalog entries and initial reads."""
from itertools import product
from bson import BSON, Binary, Code, Decimal128, Int64
from bulk_write_cases import raw_command, canonical
from bson.raw_bson import RawBSONDocument

MISSING = object()

def arguments():
    sources = [MISSING, 'base', 'missing', 'v', 'other.base', '', '$bad', 'system.views', None, True, 0, 1.5, Int64(1), [], {}, {'name': 'base'}, Binary(b'base'), Code('base')]
    pipelines = [MISSING, [], None, {}, [1], [{}], [{'$unknown': 1}],
        [{'$match': {'key': 1}}], [{'$sort': {'key': -1, '_id': 1}}],
        [{'$project': {'_id': 1, 'r': {'$type': {'$rand': {}}}}}],
        [{'$set': {'copy': '$key'}}], [{'$out': 'target'}], [{'$merge': 'target'}],
        [{'$documents': [{'_id': 99}]}]]
    return sources, pipelines

def scenarios():
    sources, pipelines = arguments()
    yield from product(range(len(sources)), range(len(pipelines)), [False, True])

def observe(rows, reference):
    pass

def capture(address, client, rows=None):
    if rows is None:
        rows = []
    sources, pipelines = arguments()
    with client(address) as connection:
        db = connection.view_creation_probe
        for source_index, pipeline_index, strict in scenarios():
            connection.drop_database(db.name)
            db.base.insert_many([{'_id': i, 'key': i % 2} for i in range(4)])
            command = {'create': 'v'}
            source, pipeline = sources[source_index], pipelines[pipeline_index]
            if source is not MISSING:
                command['viewOn'] = source
            if pipeline is not MISSING:
                command['pipeline'] = pipeline
            if strict:
                command.update(apiVersion='1', apiStrict=True)
            row = {'case': [source_index, pipeline_index, strict], 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            commands = [command, command,
                {'listCollections': 1, 'filter': {'name': 'v'}, 'cursor': {}},
                {'find': 'v', 'filter': {}, 'batchSize': 101}]
            for request in commands:
                row['requests'].append(BSON.encode(request).hex())
                reply = raw_command(address, db.name, request)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if body.get('cursor', {}).get('id', 0):
                    cursor = body['cursor']
                    db.command({'killCursors': cursor['ns'].split('.', 1)[1], 'cursors': [cursor['id']]})
                row['trace'].append(reply.raw.hex())
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    def normalize(value):
        if isinstance(value, dict):
            result = {}
            for key, child in value.items():
                if key == 'uuid' and isinstance(child, Binary) and child.subtype == 4:
                    assert len(child) == 16
                    result[key] = '<UUID>'
                elif key == 'cursor':
                    cursor = dict(child)
                    cursor['id'] = Int64(bool(cursor['id']))
                    result[key] = normalize(cursor)
                else:
                    result[key] = normalize(child)
            return result
        if isinstance(value, list):
            return [normalize(child) for child in value]
        return value
    return [[canonical(RawBSONDocument(BSON.encode(normalize(BSON(bytes.fromhex(raw)).decode())))) for raw in row['trace']] for row in rows]

def view_creations(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
