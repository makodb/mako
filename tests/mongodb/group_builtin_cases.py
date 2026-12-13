"""Native and classic group initialization of unavailable builtin variables."""
from itertools import product
from bson import BSON, Timestamp
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical


def scenarios():
    return product(range(2), range(3), [False, True], range(4), range(4), range(7), range(5))


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    variables = ['$$JS_SCOPE', '$$CLUSTER_TIME', '$$NOW', '$$USER_ROLES']
    with client(address) as connection:
        db = connection.group_builtin_probe
        previous = None
        warmed = False
        seed = None
        for phase, present, view, vi, ei, pi, gi in scenarios():
            if phase and not warmed:
                seed = raw_command(address, 'group_builtin_seed', {
                    'insert': 'rows', 'documents': [{'_id': 1, 'tick': Timestamp(0, 0)}]
                }).raw.hex()
                assert BSON(bytes.fromhex(seed)).decode()['ok'] == 1
                clock = connection.group_builtin_seed.command({
                    'find': 'rows', 'projection': {'t': '$$CLUSTER_TIME'}, 'limit': 1
                })
                assert isinstance(clock['cursor']['firstBatch'][0]['t'], Timestamp)
                warmed = True
            if previous != (phase, present, view):
                connection.drop_database(db.name)
                if present == 1:
                    db.create_collection('base')
                elif present == 2:
                    db.base.insert_many([{'_id': 0, 'v': 0}, {'_id': 1, 'v': 1}])
                setup = raw_command(address, db.name, {'create': 'v', 'viewOn': 'base', 'pipeline': []}).raw.hex()
                assert BSON(bytes.fromhex(setup)).decode()['ok'] == 1
                previous = (phase, present, view)
            variable = variables[vi]
            expression = [
                {'$eq': [variable, None]},
                {'$eq': [{'$type': variable}, 'missing']},
                {'$and': [False, {'$eq': [variable, None]}]},
                {'$cond': [False, {'$eq': [variable, None]}, True]}][ei]
            prefix = [[], [{'$match': {'_id': {'$in': []}}}], [{'$match': {'_id': 999}}],
                      [{'$project': {'_id': 1, 'v': 1}}], [{'$set': {'extra': 1}}],
                      [{'$limit': 1}], [{'$skip': 1}]][pi]
            groups = [
                {'_id': expression, 'n': {'$sum': 1}},
                {'_id': None, 'value': {'$first': expression}},
                {'_id': None, 'value': {'$sum': {'$cond': [expression, 1, 0]}}},
                {'_id': None, 'value': {'$min': expression}},
                {'_id': None, 'value': {'$firstN': {'input': '$v', 'n': {'$cond': [expression, 1, 2]}}}}]
            command = {'aggregate': 'v' if view else 'base',
                       'pipeline': [*prefix, {'$group': groups[gi]}], 'cursor': {}}
            reply = raw_command(address, db.name, command)
            rows.append({'case': [phase, present, view, vi, ei, pi, gi], 'seed': seed, 'setup': setup,
                         'command': BSON.encode(command).hex(), 'trace': [reply.raw.hex()]})
            cursor = BSON(reply.raw).decode().get('cursor', {})
            if cursor.get('id'):
                db.command({'killCursors': cursor['ns'].split('.', 1)[1], 'cursors': [cursor['id']]})
        connection.drop_database(db.name)
        connection.drop_database('group_builtin_seed')
    return rows


def normalized(rows):
    return [[canonical(RawBSONDocument(bytes.fromhex(raw))) for raw in row['trace']] for row in rows]


def group_builtins(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
