"""Plan cache command validation, missing namespaces and shape parsing."""
from itertools import product
import struct

from bson import BSON, Binary, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from cursor_resource_cases import wire_database
from predicate_cases import raw_document


def cases():
    commands = [{'planCacheClear': name} for name in [
        'rows', 'missing', '', '.', '.a', 'a.b', 'a.', 'system.foo', 'a$b', '$cmd',
        'x' * 300, 'x' * 1100, 'a\0b', 1, None, {}, [], False, Int64(1),
        Binary(b'\0' * 16, 4), ObjectId(), Regex('x'), MinKey(), MaxKey(),
    ]]
    options = [{}]
    for field, values in [
        ('query', [None, 1, [], {}, [1, 2], {'a': 1}, {'$bad': 1}, {'$and': []},
                   {'$expr': {'$size': 1}}]),
        ('sort', [None, 1, [], {}, [1, -1], {'a': 1}, {'_id': -1}, {'$natural': 1},
                  {'a': 0}, {'a': 'up'}, {'a': 1, '$natural': 1}]),
        ('projection', [None, 1, [], {}, [1, 0], {'a': 1}, {'a': 1, 'b': 0},
                        {'a': {'$eq': [1, 2]}}, {'a': {'$bad': 1}}, {'a.$': 1}]),
        ('collation', [None, 1, [], {}, {'locale': 'simple'}, {'locale': None},
                       {'locale': 1}, {'strength': 3}, {'locale': ''},
                       {'locale': 'simple\0'}, {'locale': 'simple', 'unknown': 1}]),
        ('unknown', [1, None, {}, []]),
        ('hint', ['missing_index', None, 1]),
        ('readConcern', [None, 1, False, [], {}, {'level': None}, {'level': 1},
                         {'level': 'local'}, {'level': 'majority'}, {'level': 'available'},
                         {'level': 'linearizable'}, {'level': 'snapshot'}, {'level': 'unknown'},
                         {'unknown': 1}]),
        ('writeConcern', [None, 1, False, [], {}, {'w': 1}]),
        ('maxTimeMS', [None, False, '0', [], {}, 0, 0.0, Int64(0), Decimal128('0'),
                       -1, 1.5, 2147483648, float('nan'), float('inf')]),
        ('apiStrict', [True, False]),
        ('apiDeprecationErrors', [True, False]),
    ]:
        for value in values:
            extra = {field: value}
            if field.startswith('api'):
                extra['apiVersion'] = '1'
            options.append(extra)
    for target, include_query, extra in product(['rows', 'missing'], [False, True], options):
        command = {'planCacheClear': target}
        if include_query:
            command['query'] = {}
        commands.append(command | extra)
    # Simple collation validates all option types before ignoring their values.
    for field, values in [
        ('caseLevel', [None, False, True, 0, 'false']),
        ('numericOrdering', [None, False, True, 1]),
        ('normalization', [None, False, True, 1]),
        ('backwards', [None, False, True, 0, 2, 0.1, Decimal128('0'), 'true']),
        ('strength', [None, 0, 1, 5, 6, -1, 1.5, Decimal128('3'), float('nan'), '3']),
        ('caseFirst', [None, 'upper', 'lower', 'off', 'unknown', True]),
        ('alternate', [None, 'non-ignorable', 'shifted', 'unknown', True]),
        ('maxVariable', [None, 'space', 'punct', 'unknown', 1]),
        ('version', [None, '1', '', 1]),
    ]:
        for value in values:
            commands.append({'planCacheClear': 'rows', 'query': {},
                             'collation': {'locale': 'simple', field: value}})
    errors = [
        {'query': {'$bad': 1}}, {'sort': {'x': 0}}, {'projection': {'a': 1, 'b': 0}},
        {'collation': {}}, {'sort': None}, {'projection': None}, {'collation': None},
        {'collation': {'locale': 1}}, {'query': {'$expr': {'$size': 1}}},
    ]
    for left, right in product(errors, repeat=2):
        commands.append({'planCacheClear': 'rows', 'query': {}} | left | right)
    generic_errors = [{'readConcern': 1}, {'readConcern': {'level': 'majority'}},
                      {'writeConcern': {}}, {'maxTimeMS': -1}]
    for target, extra in product(['', 1, 'rows', 'missing'], generic_errors):
        commands.append({'planCacheClear': target, 'query': None} | extra)
    for left, right in product(generic_errors, repeat=2):
        commands.append({'planCacheClear': 'rows'} | left | right)
    for query, projection, sort in product(
            [{'a': 1}, {'$expr': True}, {'$expr': {'$size': 1}}],
            [{'a.$': 1}, {'a': {'$size': 1}}, {'a': 1}],
            [{}, {'a': 0}, {'_id': -1}]):
        commands.append({'planCacheClear': 'rows', 'query': query,
                         'projection': projection, 'sort': sort})
    for target, help_value, api in product(
            ['rows', '', 1],
            [True, False, 1, 0, 0.5, None, 'x', {}, [], Decimal128('NaN'), Decimal128('-0')],
            [{}, {'apiVersion': '1', 'apiStrict': True}]):
        commands.append({'planCacheClear': target, 'help': help_value} | api)
    for extra in [
            {'readConcern': 1}, {'readConcern': {'level': 'majority'}},
            {'readConcern': {'level': 1}}, {'writeConcern': {}}, {'maxTimeMS': -1},
            {'maxTimeMS': 'x'}, {'query': None}, {'apiVersion': 1}, {'apiVersion': '2'},
            {'apiStrict': 1}, {'apiStrict': True},
            {'readConcern': 1, 'apiVersion': '1', 'apiStrict': True}]:
        commands.append({'planCacheClear': 1, 'help': True} | extra)
    return commands


def capture(database, command):
    try:
        result = database.command(command)
    except OperationFailure as error:
        return ('error', error.code, error.details.get('codeName'))
    return ('ok', result['ok'], result.get('help'))


def plan_cache_clear_cases(addresses, client):
    commands = cases()
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.plan_cache_clear_commands
            db.rows.insert_one({'_id': 1})
            actual = [capture(db, command) for command in commands]
            compare(actual, expected, commands)
            expected = actual
            connection.drop_database(db.name)
    print(f'plan_cache_clear: {len(commands)} reference comparisons passed', flush=True)
    return len(commands)


def plan_cache_clear_raw_cases(addresses, client):
    commands = []
    start = BSON.encode({'planCacheClear': 'rows', 'query': {}})[4:-1]
    for field, (tag, payload) in product(
            ['planCacheClear', 'query', 'sort', 'projection', 'collation', 'readConcern', 'help'],
            [(6, b''), (14, struct.pack('<i', 5) + b'rows\0')]):
        element = bytes([tag]) + field.encode() + b'\0' + payload
        prefix = b'' if field == 'planCacheClear' else BSON.encode({'planCacheClear': 'rows'})[4:-1]
        if field not in ['planCacheClear', 'query']:
            prefix += BSON.encode({'query': {}})[4:-1]
        commands.append(raw_document(prefix + element))
    for field, (tag, payload) in product(
            ['locale', 'strength', 'caseLevel', 'backwards', 'version'],
            [(6, b''), (14, struct.pack('<i', 7) + b'simple\0')]):
        prefix = b'' if field == 'locale' else BSON.encode({'locale': 'simple'})[4:-1]
        spec = raw_document(prefix + bytes([tag]) + field.encode() + b'\0' + payload)
        commands.append(raw_document(start + b'\x03collation\0' + spec.raw))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.plan_cache_clear_raw
            db.rows.insert_one({'_id': 1})
            with wire_database(address, db.name) as wire:
                actual = [capture(wire, command) for command in commands]
            compare(actual, expected, commands)
            expected = actual
            connection.drop_database(db.name)
    print(f'plan_cache_clear_raw: {len(commands)} reference comparisons passed', flush=True)
    return len(commands)
