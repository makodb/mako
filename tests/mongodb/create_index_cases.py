"""Ordinary createIndexes requests, catalog effects and group atomicity."""
from itertools import product
from bson import BSON, Decimal128
from pymongo.errors import OperationFailure


def request_commands():
    cases = []
    for indexes in [None, 1, {}, [], [1], [{}], [{'key': {'a': 1}}],
                    [{'name': 'a_1'}], [{'key': {}, 'name': 'empty'}]]:
        cases.append({'createIndexes': 'rows', 'indexes': indexes})
    keys = [{'a': 1}, {'a': -1}, {'a': 0}, {'a': 1.5}, {'a': True},
            {'a': Decimal128('1')}, {'a': 'other'}, {'': 1}, {'.a': 1},
            {'a.': 1}, {'a..b': 1}, {'$a': 1}, {'a.$x': 1}, {'a': 1, 'b': -1},
            {'_id': 1}, {'_id': -1}]
    keys.extend({f'f{i}': 1 for i in range(count)} for count in [32, 33])
    for key in keys:
        cases.append({'createIndexes': 'rows', 'indexes': [{'key': key, 'name': 'candidate'}]})
    options = [('name', [None, 1, '', '*', 'a\0b', 'x' * 300]),
               ('unique', [None, False, True, 0, 1, 'true']),
               ('sparse', [None, False, True, 0, 1, 'true']),
               ('hidden', [None, False, True, 0, 1, 'true']),
               ('v', [None, 0, 1, 2, 3, 2.5, '2']),
               ('background', [None, False, True, 0, 1, 'true']), ('unknown', [1])]
    for field, values in options:
        for value in values:
            spec = {'key': {'a': 1}, 'name': 'a_1', field: value}
            cases.append({'createIndexes': 'rows', 'indexes': [spec]})
    for option in [{}, {'apiVersion': '1', 'apiStrict': True}, {'commitQuorum': 0},
                   {'commitQuorum': 'majority'}, {'maxTimeMS': 0},
                   {'readConcern': {'level': 'local'}}, {'writeConcern': {'w': 1}},
                   {'unknown': 1}]:
        cases.append({'createIndexes': 'rows', 'indexes': [{'key': {'a': 1}, 'name': 'a_1'}]} | option)
    return cases


def observe(database, command):
    try:
        reply = database.command(command)
    except OperationFailure as error:
        reply = {'code': error.code, 'codeName': error.details.get('codeName')}
    return (reply, [BSON.encode(spec) for spec in database.rows.list_indexes()],
            database.list_collection_names())


def create_index_cases(addresses, client):
    expected = None
    count = 0
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (existing, command) in enumerate(product([False, True], request_commands())):
                database = connection[f'create_index_request_{index}']
                if existing:
                    database.rows.insert_many([{'_id': 1, 'a': 1}, {'_id': 2, 'a': 1}])
                actual.append(observe(database, command))
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(index, request_commands()[index % len(request_commands())], value, expected[index])
                               for index, value in enumerate(actual) if value != expected[index]]
                assert not differences, differences
            expected = actual
            count = len(actual)
    print('create_index_requests', count, 'passed', flush=True)
    return count


def create_index_conflicts(addresses, client):
    base = {'key': {'a': 1}, 'name': 'a'}
    variants = [base, base | {'name': 'other'}, base | {'name': 'other', 'unique': True},
                base | {'name': 'other', 'sparse': True}, base | {'name': 'other', 'hidden': True},
                base | {'background': True}, base | {'background': False}, base | {'sparse': False},
                base | {'key': {'a': 1.0}}, base | {'key': {'a': Decimal128('1')}},
                base | {'key': {'a': 0.5}}, base | {'hidden': True}, base | {'v': 1}]
    cases = list(product([base, base | {'unique': True}, base | {'sparse': True},
                          base | {'hidden': True}, base | {'v': 1}], variants))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for number, (existing, spec) in enumerate(cases):
                database = connection[f'create_index_conflict_{number}']
                database.rows.insert_one({'_id': 1, 'a': 1})
                database.command({'createIndexes': 'rows', 'indexes': [existing]})
                actual.append(observe(database, {'createIndexes': 'rows', 'indexes': [spec]}))
                connection.drop_database(database.name)
            for number, (state, specs) in enumerate(product(['missing', 'empty', 'populated'], [
                    [base, base], [{'key': {'_id': 1}, 'name': '_id_'}, base],
                    [{'key': {'_id': 1}, 'name': '_id_'}], [base, {'key': {'b': 1}, 'name': 'b'}]])):
                database = connection[f'create_index_counts_{number}']
                if state != 'missing':
                    database.create_collection('rows')
                if state == 'populated':
                    database.rows.insert_one({'_id': 1, 'a': 1})
                actual.append(observe(database, {'createIndexes': 'rows', 'indexes': specs}))
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(index, value, expected[index]) for index, value in enumerate(actual) if value != expected[index]]
                assert not differences, differences
            expected = actual
    print('create_index_conflicts', len(expected), 'passed', flush=True)
    return len(expected)


def create_index_atomicity(addresses, client):
    a = {'key': {'a': 1}, 'name': 'a_1'}
    b = {'key': {'b': 1}, 'name': 'b_1'}
    groups = [[a, a], [a, {'key': {'b': 1}, 'name': 'a_1'}],
              [a, {'key': {'a': 1}, 'name': 'a_again'}], [a, {'key': {'b': 1}}],
              [a, {'key': {'b': 0}, 'name': 'bad'}], [a, b | {'unique': True}],
              [b | {'unique': True}, a], [a | {'unique': True}, b], [b, a | {'unique': True}],
              [a | {'sparse': True}], [a | {'hidden': True}], [a | {'background': True}],
              [a | {'v': 1}], [a | {'v': 2}], [a | {'unique': False}]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for number, (existing, specs) in enumerate(product([False, True], groups)):
                database = connection[f'create_index_atomic_{number}']
                if existing:
                    database.rows.insert_many([{'_id': 1, 'a': 1, 'b': 1}, {'_id': 2, 'a': 2, 'b': 1}])
                actual.append(observe(database, {'createIndexes': 'rows', 'indexes': specs}))
                if existing:
                    assert list(database.rows.find().sort('_id')) == [
                        {'_id': 1, 'a': 1, 'b': 1}, {'_id': 2, 'a': 2, 'b': 1}]
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(index, value, expected[index]) for index, value in enumerate(actual) if value != expected[index]]
                assert not differences, differences
            expected = actual
    print('create_index_atomicity', len(expected), 'passed', flush=True)
    return len(expected)


def create_index_writes(addresses, client):
    patterns = [({'a': 1}, {}), ({'a': 1}, {'unique': True}),
                ({'a': -1}, {'unique': True, 'sparse': True}),
                ({'a': 1, 'b': -1}, {'unique': True, 'sparse': True}),
                ({'items.x': 1, 'items.y': -1}, {'unique': True}),
                ({'_id': 1, 'a': -1}, {}), ({'a': 1, 'a.b': 1}, {}),
                ({'a': 1, 'b': 1, 'c': -1}, {'hidden': True, 'background': True})]
    writes = [
        {'insert': 'rows', 'documents': [{'_id': 3, 'a': 1, 'b': 1, 'items': [{'x': 1, 'y': 1}]}]},
        {'insert': 'rows', 'documents': [{'_id': 4}]},
        {'insert': 'rows', 'documents': [{'_id': 5, 'a': [3, 4, 4], 'b': 5,
                                         'items': [{'x': 5, 'y': 6}, {'x': 7, 'y': 8}]}]},
        {'insert': 'rows', 'documents': [{'_id': 6, 'a': [1, 2], 'b': [3, 4]}]},
        {'update': 'rows', 'updates': [{'q': {'_id': 2}, 'u': {'$set': {'a': 1}}}]},
        {'update': 'rows', 'updates': [{'q': {'_id': 1}, 'u': {'$set': {'a': 10, 'items': [{'x': 10, 'y': 11}]}}}]},
        {'delete': 'rows', 'deletes': [{'q': {'_id': 3}, 'limit': 1}]},
        {'update': 'rows', 'updates': [{'q': {'_id': 1}, 'u': {'a': None, 'items': [{'x': 20, 'y': 21}, {'x': 20, 'y': 21}]}}]},
        {'update': 'rows', 'updates': [{'q': {'_id': 2}, 'u': {'$set': {'a': [20, 21], 'b': [30, 31]}}}]},
        {'update': 'rows', 'updates': [{'q': {'_id': 99}, 'u': {'$set': {'a': 99, 'b': 99, 'items': [{'x': 99, 'y': 99}]}}, 'upsert': True}]},
        {'delete': 'rows', 'deletes': [{'q': {'_id': {'$gte': 4}}, 'limit': 0}]},
        {'drop': 'rows'},
    ]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for number, (version, (pattern, options)) in enumerate(product([1, 2], patterns)):
                database = connection[f'create_index_writes_{number}']
                database.rows.insert_many([{'_id': index, 'a': index, 'b': index,
                                            'items': [{'x': index, 'y': index}]} for index in [1, 2]])
                name = database.rows.create_index(list(pattern.items()), v=version, **options)
                actual.append((name, [BSON.encode(spec) for spec in database.rows.list_indexes()]))
                for command in writes:
                    reply = database.command(command)
                    if 'writeErrors' in reply:
                        reply['writeErrors'] = [{key: error[key] for key in ['index', 'code']}
                                                for error in reply['writeErrors']]
                    actual.append((reply, [BSON.encode(row) for row in database.rows.find().sort('_id')]))
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(index, value, expected[index]) for index, value in enumerate(actual) if value != expected[index]]
                assert not differences, differences
            expected = actual
    print('create_index_writes', len(expected), 'passed', flush=True)
    return len(expected)


def create_index_limit(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.create_index_limit
            specs = [{'key': {f'f{number}': 1}, 'name': f'index{number}'} for number in range(64)]
            actual = []
            for selected in [specs[:63], [specs[63]], [specs[0]], [specs[0], specs[63]]]:
                actual.append(observe(database, {'createIndexes': 'rows', 'indexes': selected}))
            actual.append(database.command({'drop': 'rows'}))
            connection.drop_database(database.name)
            if expected is not None:
                assert actual == expected, (actual, expected)
            expected = actual
    print('create_index_limit', len(expected), 'passed', flush=True)
    return len(expected)
