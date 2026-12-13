"""Error priority between unavailable group and source builtin variables."""
from itertools import product
from bson import BSON, Timestamp
from bson.raw_bson import RawBSONDocument
from bulk_write_cases import raw_command, canonical


def scenarios():
    return product(range(2), range(3), range(8))


def capture(address, client, rows=None):
    if rows is None:
        rows = []
    js = {'$eq': ['$$JS_SCOPE', None]}
    clock = {'$eq': ['$$CLUSTER_TIME', None]}
    pipelines = [
        [{'$match': {'$expr': js}}, {'$group': {'_id': None, 'value': {'$first': clock}}}],
        [{'$match': {'$expr': clock}}, {'$group': {'_id': None, 'value': {'$first': js}}}],
        [{'$group': {'_id': js, 'value': {'$first': clock}}}],
        [{'$group': {'_id': clock, 'value': {'$first': js}}}],
        [{'$group': {'_id': None, 'a': {'$first': js}, 'b': {'$first': clock}}}],
        [{'$group': {'_id': None, 'a': {'$first': clock}, 'b': {'$first': js}}}],
        [{'$group': {'_id': None, 'value': {'$firstN': {'input': js, 'n': {'$cond': [clock, 1, 2]}}}}}],
        [{'$group': {'_id': None, 'value': {'$firstN': {'input': clock, 'n': {'$cond': [js, 1, 2]}}}}}]]
    with client(address) as connection:
        db = connection.group_builtin_order_probe
        previous = None
        warmed = False
        for phase, present, shape in scenarios():
            if phase and not warmed:
                connection.group_builtin_order_seed.rows.insert_one({'_id': 1, 'tick': Timestamp(0, 0)})
                projected = connection.group_builtin_order_seed.command({'find': 'rows', 'projection': {'t': '$$CLUSTER_TIME'}, 'limit': 1})
                assert isinstance(projected['cursor']['firstBatch'][0]['t'], Timestamp)
                warmed = True
            if previous != (phase, present):
                connection.drop_database(db.name)
                if present == 1:
                    db.create_collection('base')
                elif present == 2:
                    db.base.insert_one({'_id': 1})
                previous = (phase, present)
            command = {'aggregate': 'base', 'pipeline': pipelines[shape], 'cursor': {}}
            reply = raw_command(address, db.name, command)
            rows.append({'case': [phase, present, shape], 'command': BSON.encode(command).hex(), 'trace': [reply.raw.hex()]})
        connection.drop_database(db.name)
        connection.drop_database('group_builtin_order_seed')
    return rows


def normalized(rows):
    return [[canonical(RawBSONDocument(bytes.fromhex(raw))) for raw in row['trace']] for row in rows]


def group_builtin_order(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
