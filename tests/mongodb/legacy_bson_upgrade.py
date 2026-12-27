"""Reopen index format 1 databases with the byte-preserving BSON implementation."""
from bson import BSON, Binary
from compression_cases import exchange
from legacy_bson_cases import normalize
from wire_bson_cases import raw_message


DATABASE = 'legacy_bson_upgrade'
COLLECTIONS = ['scalar', 'nested', 'compound', 'multikey']


def documents(collection):
    rows = []
    for size in [0, 1, 2, 3, 4, 7, 8, 63, 255, 256, 1024, 4096]:
        for byte in [0, 255]:
            # Empty binary has only one distinct value.
            if size == 0 and byte == 255:
                continue
            binary = Binary(bytes([byte]) * size, subtype=2)
            value = {'inside': binary} if collection == 'nested' else binary
            if collection == 'multikey':
                value = [binary, Binary(b'generic')]
            identifier = {'inside': binary} if collection == 'nested' else binary
            rows.append({'_id': identifier, 'value': value, 'bucket': len(rows) % 3})
    return rows


def seed(address, client):
    with client(address) as connection:
        connection.drop_database(DATABASE)
        db = connection[DATABASE]
        for name in COLLECTIONS:
            db[name].insert_many(documents(name))
            db[name].create_index([('value', 1)], name='value', unique=name != 'multikey')
            db[name].create_index([('bucket', 1), ('value', -1)], name='compound')


def reads():
    commands = []
    for name in COLLECTIONS:
        rows = documents(name)
        base = {'find': name, '$db': DATABASE, 'batchSize': 100, 'singleBatch': True}
        for hint in ['_id_', 'value', 'compound']:
            commands.append(base | {'filter': {}, 'hint': hint, 'sort': {'_id': 1}})
        for row in rows:
            commands.append(base | {'filter': {'_id': row['_id']}, 'hint': '_id_'})
            value = row['value'][0] if name == 'multikey' else row['value']
            commands.append(base | {'filter': {'value': value}, 'hint': 'value'})
        for row in rows[::5]:
            value = row['value'][0] if name == 'multikey' else row['value']
            for operator in ['$lt', '$gte']:
                commands.append(base | {'filter': {'value': {operator: value}},
                                        'hint': 'value', 'sort': {'_id': 1}})
        for direction in [-1, 1]:
            commands.append(base | {'filter': {}, 'hint': 'compound',
                                    'sort': {'bucket': direction, 'value': -direction, '_id': 1}})
    return commands


def writes():
    commands = []
    for name in COLLECTIONS:
        rows = documents(name)
        commands.append({'insert': name, '$db': DATABASE, 'documents': [rows[7]]})
        commands.append({'update': name, '$db': DATABASE,
                         'updates': [{'q': {'_id': rows[-1]['_id']}, 'u': {'$set': {'bucket': 9}}}]})
        commands.append({'delete': name, '$db': DATABASE,
                         'deletes': [{'q': {'_id': rows[3]['_id']}, 'limit': 1}]})
        commands.append({'insert': name, '$db': DATABASE, 'documents': [rows[3]]})
    return commands


def capture(address, commands):
    rows = []
    for index, command in enumerate(commands):
        row = {'case': index}
        row['result'] = exchange(address, raw_message(BSON.encode(command)), row)
        rows.append(row)
    return rows


def compare_rows(actual, expected):
    assert len(actual) == len(expected)
    differences = [index for index, (a, b) in enumerate(zip(actual, expected, strict=True))
                   if a['case'] != b['case'] or normalize(a['result']) != normalize(b['result'])]
    assert not differences, differences[:20]
    return len(actual)
