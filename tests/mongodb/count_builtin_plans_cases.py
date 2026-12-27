"""Count builtin availability across collection plans and view expansion."""
from itertools import product
from bson import BSON, Timestamp
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical


def scenarios():
    return product(range(2), range(3), [False, True], range(11), range(5), range(10))


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    variables = ['$$NOW', '$$NOW.foo', '$$USER_ROLES', '$$USER_ROLES.foo',
                 '$$CLUSTER_TIME', '$$CLUSTER_TIME.foo', '$$JS_SCOPE',
                 '$$SEARCH_META', '$$REMOVE', '$$ROOT', '$$CURRENT']
    with client(address) as connection:
        db = connection.count_builtin_plans_probe
        previous = None
        warmed = False
        seed = None
        for phase, present, view, vi, ei, plan in scenarios():
            if phase and not warmed:
                seed = raw_command(address, 'count_builtin_plans_seed', {
                    'insert': 'rows', 'documents': [{'_id': 1, 'tick': Timestamp(0, 0)}]
                }).raw.hex()
                assert BSON(bytes.fromhex(seed)).decode()['ok'] == 1
                clock = connection.count_builtin_plans_seed.command({
                    'find': 'rows', 'projection': {'t': '$$CLUSTER_TIME'}, 'limit': 1
                })
                assert isinstance(clock['cursor']['firstBatch'][0]['t'], Timestamp)
                warmed = True
            if previous != (phase, present, view):
                connection.drop_database(db.name)
                setup = []
                if present:
                    setup.append(raw_command(address, db.name, {'create': 'base'}).raw.hex())
                    setup.append(raw_command(address, db.name, {
                        'createIndexes': 'base', 'indexes': [
                            {'key': {'key': 1}, 'name': 'ordinary'},
                            {'key': {'sparse': 1}, 'name': 'sparse', 'sparse': True},
                            {'key': {'key': 'hashed'}, 'name': 'hashed'}]
                    }).raw.hex())
                if present == 2:
                    db.base.insert_many([{'_id': 0, 'key': 0, 'sparse': 0},
                                         {'_id': 1, 'key': 1, 'sparse': 1}])
                setup.append(raw_command(address, db.name, {
                    'create': 'v', 'viewOn': 'base', 'pipeline': []
                }).raw.hex())
                assert all(BSON(bytes.fromhex(raw)).decode()['ok'] == 1 for raw in setup)
                previous = (phase, present, view)
            variable = variables[vi]
            expressions = [
                {'$eq': [variable, None]},
                {'$eq': [{'$type': variable}, 'missing']},
                {'$and': [False, {'$eq': [variable, None]}]},
                {'$cond': [False, {'$eq': [variable, None]}, True]},
                {'$eq': [{'$ifNull': [variable, None]}, None]}]
            query = {'$expr': expressions[ei]}
            command = {'count': 'v' if view else 'base', 'query': query}
            if plan == 1:
                query['_id'] = 999
            elif plan == 2:
                query['_id'] = {'$in': []}
            elif plan == 3:
                command['hint'] = {'_id': 1}
            elif plan == 4:
                command['hint'] = {'$natural': 1}
            elif plan in [5, 6, 7]:
                command['hint'] = ['ordinary', 'sparse', 'hashed'][plan - 5]
            elif plan in [8, 9]:
                command['hint'] = 'ordinary'
                query['key'] = 0 if plan == 8 else 999
            reply = raw_command(address, db.name, command)
            rows.append({'case': [phase, present, view, vi, ei, plan], 'seed': seed,
                         'setup': setup, 'command': BSON.encode(command).hex(),
                         'trace': [reply.raw.hex()]})
        connection.drop_database(db.name)
        connection.drop_database('count_builtin_plans_seed')
    return rows


def normalized(rows):
    return [[canonical(RawBSONDocument(bytes.fromhex(raw))) for raw in row['trace']] for row in rows]


def count_builtin_plans(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
