"""Deferred builtin errors in projections, writes, groups and nested pipelines."""
from itertools import product
from bson import BSON, Timestamp
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical


def scenarios():
    return product(range(2), range(3), range(6), range(4), range(8))


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    variables = ['$$JS_SCOPE', '$$JS_SCOPE.foo', '$$IS_MAP_REDUCE',
                 '$$NOW', '$$USER_ROLES', '$$CLUSTER_TIME']
    with client(address) as connection:
        db = connection.builtin_runtime_context_probe
        warmed = False
        seed = None
        for phase, present, vi, ei, kind in scenarios():
            if phase and not warmed:
                seed = raw_command(address, 'builtin_runtime_context_seed', {
                    'insert': 'rows', 'documents': [{'_id': 1, 'tick': Timestamp(0, 0)}]
                }).raw.hex()
                assert BSON(bytes.fromhex(seed)).decode()['ok'] == 1
                clock = connection.builtin_runtime_context_seed.command({
                    'find': 'rows', 'projection': {'t': '$$CLUSTER_TIME'}, 'limit': 1
                })
                assert isinstance(clock['cursor']['firstBatch'][0]['t'], Timestamp)
                warmed = True
            connection.drop_database(db.name)
            if present == 1:
                db.create_collection('base')
            elif present == 2:
                db.base.insert_many([{'_id': 0, 'v': 0}, {'_id': 1, 'v': 1}])
            variable = variables[vi]
            expression = [
                {'$eq': [variable, None]},
                {'$eq': [{'$type': variable}, 'missing']},
                {'$and': [False, {'$eq': [variable, None]}]},
                {'$cond': [False, {'$eq': [variable, None]}, True]}][ei]
            project = {'$project': {'_id': 1, 'value': expression}}
            commands = [
                {'find': 'base', 'projection': project['$project']},
                {'aggregate': 'base', 'pipeline': [project], 'cursor': {}},
                {'aggregate': 'base', 'pipeline': [{'$group': {'_id': None, 'value': {'$first': expression}}}], 'cursor': {}},
                {'update': 'base', 'updates': [{'q': {}, 'u': [{'$set': {'value': expression}}], 'multi': True}]},
                {'findAndModify': 'base', 'query': {'_id': 0}, 'update': [{'$set': {'value': expression}}], 'new': True},
                {'aggregate': 'base', 'pipeline': [{'$facet': {'values': [project]}}], 'cursor': {}},
                {'aggregate': 1, 'pipeline': [{'$documents': [{}]}, {'$lookup': {'from': 'base', 'pipeline': [project], 'as': 'values'}}], 'cursor': {}},
                {'aggregate': 'base', 'pipeline': [{'$set': {'value': expression}}], 'cursor': {}}]
            command = commands[kind]
            reply = raw_command(address, db.name, command)
            state = raw_command(address, db.name, {'find': 'base', 'sort': {'_id': 1}})
            rows.append({'case': [phase, present, vi, ei, kind], 'seed': seed,
                         'command': BSON.encode(command).hex(),
                         'trace': [reply.raw.hex(), state.raw.hex()]})
            for raw in [reply, state]:
                cursor = BSON(raw.raw).decode().get('cursor', {})
                if cursor.get('id'):
                    db.command({'killCursors': cursor['ns'].split('.', 1)[1], 'cursors': [cursor['id']]})
        connection.drop_database(db.name)
        connection.drop_database('builtin_runtime_context_seed')
    return rows


def normalized(rows):
    return [[canonical(RawBSONDocument(bytes.fromhex(raw))) for raw in row['trace']] for row in rows]


def builtin_runtime_contexts(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
