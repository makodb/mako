"""Exact planner diagnostics: normalization, catalog choices and raw bytes."""
from itertools import product
import math
import struct
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, Regex
from bson.datetime_ms import DatetimeMS
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from raw_bson_string_cases import RawString, document
from wire_depth_cases import nested


def observe(db, command):
    result = []
    for _ in range(100):
        try:
            reply = db.command(command, codec_options=CodecOptions(unicode_decode_error_handler="surrogateescape"))
        except OperationFailure as error:
            result.append({'code': error.code, 'codeName': error.details.get('codeName'),
                           'errmsg': error.details['errmsg'].encode('utf8', 'surrogateescape').hex()})
            return result
        if 'cursor' not in reply:
            result.append(reply); return result
        cursor = reply['cursor']
        result.append({'rows': [BSON.encode(row).hex() for row in cursor.get('firstBatch', cursor.get('nextBatch'))],
                       'open': bool(cursor['id'])})
        if not cursor['id']: return result
        command = {'getMore': Int64(cursor['id']), 'collection': cursor['ns'].split('.', 1)[1], 'batchSize': 2}
    raise AssertionError('cursor did not terminate')


def command_for(kind, query):
    if kind == 'find': return {'find': 'rows', 'filter': query, 'hint': 'absent'}
    if kind == 'count': return {'count': 'rows', 'query': query, 'hint': 'absent'}
    return {'aggregate': 'rows', 'pipeline': [{'$match': query}], 'cursor': {}, 'hint': 'absent'}


def run(addresses, client, name, commands):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(name); db.rows.insert_one({'_id': 1, 'a': 2})
            actual = [observe(db, command) for command in commands]
            compare(actual, expected, list(range(len(commands)))); expected = actual
            connection.drop_database(name)
    return len(commands)


def hint_diagnostic_normalization(addresses, client):
    queries = [
        {'a': {'$in': [1, 1]}}, {'a': {'$in': [1.0, Int64(1), Decimal128('1')]}},
        {'a': {'$in': [None, None]}}, {'a': {'$in': [Regex('b'), Regex('a')]}},
        {'a': {'$in': [Regex('b'), Regex('b')]}}, {'a': {'$in': [Regex('a'), None, 2, None]}},
        {'a': {'$nin': [1, 1]}}, {'a': {'$all': [1.0, 1, 2]}},
        {'a': {'$type': ['number', 'int']}}, {'a': {'$type': ['number', 'double', 'string', 'long']}},
        {'a': {'$type': [1, 16, 18, 19]}}, {'a': {'$type': ['maxKey', 'minKey', 'string']}},
        {'a': {'$bitsAllSet': [4, 0, 4]}}, {'a': {'$bitsAnyClear': [64, 1, 0]}},
        {'a': {'$regex': 'x', '$options': 'mi'}}, {'a': {'$regex': 'x', '$options': 'iiu'}},
        {'$or': [{'a': 3}, {'a': 1}, {'a': 3}]}, {'$or': [{'a': 2}, {'b': 3}, {'a': 1}]},
        {'$or': [{'a': Regex('b')}, {'a': 1}, {'a': Regex('a')}]},
        {'$and': [{'a': 1.0}, {'a': 1}, {'a': {'$type': 'number'}}]},
        {'$and': [{'a': {'$exists': False}}, {'b': 2}]},
        {'$nor': [{'a': 1}]}, {'$nor': [{'a': {'$in': []}}]},
        {'$nor': [{'$and': [{'a': 1}, {'b': 2}]}]},
        {'$and': [{'a': {'$in': []}}, {'b': 2}]},
        {'$or': [{'a': {'$in': []}}, {'b': 2}]}, {'$or': [{}, {'b': 2}]},
        {'a': {'$elemMatch': {'$in': [1, 1], '$gte': 0}}},
        {'a': {'$elemMatch': {'b': {'$in': [1, 1]}, 'c': {'$exists': False}}}},
    ]
    queries += [{'$expr': {operator: operands}} for operator, operands in product(
        ['$eq', '$ne', '$gt', '$gte', '$lt', '$lte'], [['$a', 1], [1, '$a'], ['$a', None], ['$a', [1, 2]]])]
    queries += [{'$expr': {operator: [{'$gt': ['$a', 1]}, {'$lt': ['$b', 5]}]}} for operator in ['$and', '$or']]
    return run(addresses, client, 'hint_diagnostic_normalization',
               [command_for(kind, query) for kind, query in product(['find', 'aggregate', 'count'], queries)])


def legacy_condition(tag, payload):
    body = bytes([tag]) + b'$eq\0' + payload
    return RawBSONDocument(struct.pack('<i', len(body) + 5) + body + b'\0')


def hint_diagnostic_values(addresses, client):
    values = ['x' * count for count in [69, 70, 79, 80, 149, 150, 159, 160, 161]]
    values += ['a' * 149 + '你' * 5, 'é' * 81, '😀' * 41, '"\\\n\0' * 50]
    values += [Code('x' * count) for count in [69, 70, 79, 80, 81]]
    values += [Code('x\0y', {'a': 'z' * 160}), Code('x' * 90, {'a': 1})]
    values += [Binary(bytes(range(count)), subtype) for count, subtype in product([0, 16, 70, 80, 81], [0, 2, 4, 128])]
    values += [0.00009999999999999999, 1e-4, 1e15, 1e16, 1.2345678901234567, -0.0,
               math.copysign(float('nan'), -1), float('inf'), Decimal128('-NaN'), Decimal128('-Infinity'),
               DatetimeMS(-1), DatetimeMS(253402300800000), MinKey(), MaxKey()]
    values += [nested(kind, depth, 'x') for kind, depth in product(['object', 'array'], [98, 99, 100, 101, 102])]
    values += [nested('scope', depth, 1) for depth in [1, 49, 50, 51]]
    values += [nested('object', 100, Code('x', {'a': {'b': 1}}))]
    queries = [{'a': {'$eq': value}} for value in values]
    queries += [{'a': document(**{'$eq': RawString(value)})} for value in [b'\xff', b'a\0\xff', b'x' * 149 + b'\xc3' * 20]]
    for namespace in [b'db.rows', b'a\0b', b'x' * 170]:
        payload = struct.pack('<i', len(namespace) + 1) + namespace + b'\0' + bytes.fromhex('0123456789abcdef01234567')
        queries.append({'a': legacy_condition(12, payload)})
    queries += [{'$expr': {'$eq': ['$a', {'$literal': value}]}} for value in values[:33] + values[38:54]]
    return run(addresses, client, 'hint_diagnostic_values', [command_for('find', query) for query in queries])


def hint_diagnostic_options(addresses, client):
    commands = []
    for kind, collation in product(['find', 'aggregate', 'count'], [None, {}, {'locale': 'simple'},
            {'locale': 'simple', 'strength': 1, 'version': 'x'}, {'strength': 1, 'locale': 'simple'}]):
        command = command_for(kind, {'a': 1})
        if collation is not None: command['collation'] = collation
        commands.append(command)
    for options in [{'batchSize': None}, {'batchSize': 0}, {'batchSize': 2.5}, {'skip': 2, 'limit': 3},
                    {'sort': {'a': 1.0}}, {'projection': {'a': '$a', '_id': 0}},
                    {'projection': {'r': {'$add': [1, 2]}, '_id': 0}}]:
        commands.append({**command_for('find', {'a': 1}), **options})
    pipelines = [[], [{'$skip': 2}], [{'$limit': 7}], [{'$skip': 2}, {'$limit': 7}],
                 [{'$limit': 7}, {'$skip': 2}], [{'$limit': 2}, {'$skip': 7}],
                 [{'$sort': {'a': 1}}, {'$skip': 2}, {'$limit': 7}],
                 [{'$sort': {'a': 1}}, {'$limit': 7}, {'$skip': 2}]]
    for pipeline, projection in product(pipelines, [{}, {'a': 1}, {'a.b': 1, '_id': 0},
                {'r': {'$add': ['$a', 1]}, '_id': 0}, {'r': {'$add': [1, 2]}, '_id': 0}]):
        stages = [{'$match': {'a': 1}}] + pipeline
        if projection: stages += [{'$project': projection}]
        commands.append({'aggregate': 'rows', 'pipeline': stages, 'cursor': {'batchSize': 0}, 'hint': 'absent'})
    return run(addresses, client, 'hint_diagnostic_options', commands)


def hint_diagnostic_catalog(addresses, client):
    catalogs = [[], [('candidate', {'hidden': True})], [('sparse', {'sparse': True}), ('ordinary', {})],
                [('unique', {'unique': True}), ('ordinary', {})],
                [('é\'"first', {'sparse': True}), ('second', {}), ('third', {'unique': True})]]
    cases = [(catalog, multikey, strict, kind, query, batch)
             for catalog, multikey, strict, kind, query, batch in product(range(len(catalogs)), [False, True], [False, True],
                ['find', 'aggregate', 'count'], [{}, {'a': 2}, {'_id': 1}], [None, 0, 101]) if kind != 'count' or batch is None]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.hint_diagnostic_catalog; actual = []
            for catalog, multikey, strict in product(range(len(catalogs)), [False, True], [False, True]):
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id': 1, 'a': [1, 2] if multikey else 2}, {'_id': 2, 'a': 3}])
                for name, options in catalogs[catalog]: db.rows.create_index('a', name=name, **options)
                for case in [case for case in cases if case[:3] == (catalog, multikey, strict)]:
                    _, _, _, kind, query, batch = case
                    command = command_for(kind, query); command['hint'] = {'a': 1}
                    if kind == 'find':
                        command['sort'] = {'a': 1}
                        if batch is not None: command['batchSize'] = batch
                    elif kind == 'aggregate':
                        command['pipeline'].append({'$sort': {'a': 1}})
                        if batch is not None: command['cursor']['batchSize'] = batch
                    if strict: command.update(apiVersion='1', apiStrict=True)
                    actual.append(observe(db, command))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
