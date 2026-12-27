"""dropIndexes selectors, atomic catalog effects and write enforcement."""
from itertools import product
from bson import BSON, Decimal128
from pymongo.errors import OperationFailure


def request_commands():
    selectors = [None, 1, True, [], {}, '', '*', '_id_', 'a', 'missing',
                 {'a': 1}, {'a': 1.0}, {'a': Decimal128('1')}, {'a': -1}, {'_id': 1},
                 {'a': 1, 'b': -1}, ['a'], ['a', 'b'], ['a', 'a'], ['a', 'missing'],
                 ['missing', 'a'], ['a', '_id_'], ['_id_', 'a'], ['*'], ['a', '*'], ['*', 'a'],
                 [1], ['a', 1], [{'a': 1}], {'a': 'text'}, {'a': True}]
    commands = [{'dropIndexes': 'rows', 'index': selector} for selector in selectors]
    commands.append({'dropIndexes': 'rows'})
    commands.extend({'dropIndexes': 'rows', 'index': 'a'} | option for option in [
        {'unknown': 1}, {'maxTimeMS': 0}, {'maxTimeMS': -1}, {'maxTimeMS': 'a'},
        {'readConcern': {'level': 'local'}}, {'readConcern': {'level': 'majority'}},
        {'writeConcern': {'w': 1}}, {'apiVersion': '1', 'apiStrict': True}])
    return commands


def capture(database, command):
    try:
        return database.command(command)
    except OperationFailure as error:
        return {'code': error.code, 'codeName': error.details.get('codeName')}


def drop_index_cases(addresses, client):
    cases = list(product(['missing', 'id', 'secondary', 'ambiguous'], request_commands()))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for number, (state, request) in enumerate(cases):
                database = connection[f'drop_index_request_{number}']
                if state != 'missing':
                    database.rows.insert_one({'_id': 1, 'a': 1, 'b': 2})
                if state in ['secondary', 'ambiguous']:
                    database.command({'createIndexes': 'rows', 'indexes': [
                        {'key': {'a': 1}, 'name': 'a'}, {'key': {'b': -1}, 'name': 'b'}]})
                if state == 'ambiguous':
                    database.rows.create_index([('a', 1)], name='au', unique=True)
                actual.append((capture(database, request),
                               [BSON.encode(spec) for spec in database.rows.list_indexes()],
                               [BSON.encode(row) for row in database.rows.find()]))
                connection.drop_database(database.name)
            if expected is not None:
                differences = [(cases[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('drop_index_requests', len(expected), 'passed', flush=True)
    return len(expected)


def drop_index_writes(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.drop_index_writes
            database.rows.insert_many([{'_id': 1, 'a': 1, 'b': 1}, {'_id': 2, 'a': 2, 'b': 2}])
            database.rows.create_index([('a', 1)], name='a', unique=True)
            database.rows.create_index([('b', 1)], name='b', unique=True)
            commands = [
                {'dropIndexes': 'rows', 'index': ['a', 'missing']},
                {'insert': 'rows', 'documents': [{'_id': 3, 'a': 1, 'b': 3}]},
                {'dropIndexes': 'rows', 'index': 'a'},
                {'insert': 'rows', 'documents': [{'_id': 3, 'a': 1, 'b': 3}]},
                {'insert': 'rows', 'documents': [{'_id': 4, 'a': 4, 'b': 1}]},
                {'createIndexes': 'rows', 'indexes': [{'key': {'a': 1}, 'name': 'a', 'unique': True}]},
                {'delete': 'rows', 'deletes': [{'q': {'_id': 3}, 'limit': 1}]},
                {'createIndexes': 'rows', 'indexes': [{'key': {'a': 1}, 'name': 'a', 'unique': True}]},
                {'dropIndexes': 'rows', 'index': '*'},
                {'insert': 'rows', 'documents': [{'_id': 4, 'a': 1, 'b': 1}]},
                {'insert': 'rows', 'documents': [{'_id': 1, 'a': 99, 'b': 99}]},
            ]
            actual = []
            for command in commands:
                response = capture(database, command)
                if 'writeErrors' in response:
                    response['writeErrors'] = [{k: error[k] for k in ['index', 'code']}
                                               for error in response['writeErrors']]
                actual.append((response, [BSON.encode(spec) for spec in database.rows.list_indexes()],
                               [BSON.encode(row) for row in database.rows.find().sort('_id')]))
            connection.drop_database(database.name)
            if expected is not None:
                differences = [(commands[i], value, expected[i]) for i, value in enumerate(actual)
                               if value != expected[i]]
                assert not differences, differences
            expected = actual
    print('drop_index_writes', len(expected), 'passed', flush=True)
    return len(expected)
