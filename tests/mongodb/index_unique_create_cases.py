"""Creating prepared indexes: option parsing, duplicate builds, catalog and writes."""
from itertools import product
from bson import BSON
from bulk_write_cases import raw_command
from view_creation_probe_v2 import normalized as generic_normalized
import re
from uuid import UUID


def normalized(rows):
    uuid = r'[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
    pattern = re.compile(r'\AIndex build failed: (' + uuid + r'): Collection index_unique_create_probe\.rows \( (' + uuid + r') \) :: caused by :: ')
    copied = []
    for row in rows:
        trace = []
        for raw in row['trace']:
            reply = BSON(bytes.fromhex(raw)).decode()
            message = reply.get('errmsg', '')
            match = pattern.match(message)
            if match:
                UUID(match[1]); UUID(match[2])
                reply['errmsg'] = 'Index build failed: <build UUID>: Collection index_unique_create_probe.rows ( <collection UUID> ) :: caused by :: ' + message[match.end():]
            trace.append(BSON.encode(reply).hex())
        copied.append({**row, 'trace': trace})
    return generic_normalized(copied)


def scenarios():
    prepared = [False, True, None, 0, 1, 'bad']
    for state, unique, prepare, strict in product(['missing', 'empty', 'clean', 'duplicate', 'array'], range(3), range(6), [False, True]):
        spec = {'key': {'key': 1}, 'name': 'candidate', 'prepareUnique': prepared[prepare]}
        if unique:
            spec['unique'] = unique == 2
        command = {'createIndexes': 'rows', 'indexes': [spec]}
        if strict:
            command.update(apiVersion='1', apiStrict=True)
        yield [state, unique, prepare, strict], command


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.index_unique_create_probe
        for case, command in scenarios():
            connection.drop_database(db.name)
            state = case[0]
            setup = []
            if state == 'empty':
                setup = [{'create': 'rows'}]
            if state in ['clean', 'duplicate', 'array']:
                first, second = ([0, 1], [1, 2]) if state == 'array' else (0, 0 if state == 'duplicate' else 1)
                setup = [{'insert': 'rows', 'documents': [{'_id': 0, 'key': first}, {'_id': 1, 'key': second}]}]
            trace = [raw_command(address, db.name, request).raw.hex() for request in setup]
            trace.extend(raw_command(address, db.name, request).raw.hex() for request in [command, command, {'listIndexes': 'rows', 'cursor': {}}, {'insert': 'rows', 'documents': [{'_id': 99, 'key': 0}]}, {'find': 'rows', 'filter': {}, 'sort': {'_id': 1}}])
            rows.append({'case': case, 'request': BSON.encode(command).hex(), 'trace': trace})
        connection.drop_database(db.name)
    return rows


def index_unique_creations(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
