"""Count command parsing, encoded index counts and trial cardinality against 8.0."""
from itertools import product

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, Regex
from pymongo.errors import OperationFailure

from aggregate_cases import compare


def reply(database, command):
    try:
        response = database.command(command)
    except OperationFailure as error:
        return ('error', error.code, error.details.get('codeName'))
    if 'n' in response:
        return ('count', response['n'], type(response['n']).__name__)
    return response


def count_parser(addresses, client):
    values = [None, True, False, '', '1', [], {}, -2, -1, 0, 1, 2, 1.0, -0.5, 1.5,
              float('nan'), float('inf'), float('-inf'), Int64(2**63-1), -2**63,
              float(2**63), Decimal128('1'), Decimal128('1.5'), Decimal128('0.5'),
              Decimal128('9223372036854775808'), Decimal128('NaN'), Decimal128('Infinity')]
    commands = [{'count': collection, field: value}
                for collection, field, value in product(['rows', 'missing'],
                    ['query', 'limit', 'skip', 'hint', 'fields', 'mirrored', 'collation', 'readConcern', '$queryOptions'], values)]
    commands += [{'count': 'rows', 'maxTimeMS': value} for value in
                 [None, True, False, '', '1', [], {}, -1, 0, -0.5, 1.5, float('nan'),
                  float('inf'), Int64(2**63-1), float(2**63), Decimal128('NaN')]]
    commands += [{'count': name} for name in [None, True, 1, 1.0, {}, [], Binary(b'abc'), '', '.',
                 '.a', 'a..b', 'a.', '$bad', 'a$b', 'a\0b', 'system.foo', '1', 'a'*300]]
    commands += [{'count': 'rows', 'readConcern': concern} for concern in
                 [{}, {'level': None}, {'level': 1}, {'level': ''}, {'level': 'bad'}, {'bad': 1}]
                 + [{'level': level} for level in ['local', 'available', 'majority', 'snapshot', 'linearizable']]]
    commands += [{'count': 'rows', **options} for options in [
        {'foo': 1}, {'query': {'x': {'$wat': 1}}}, {'query': {'$expr': {'$size': 1}}},
        {'collation': {'locale': 'simple'}}, {'collation': {'locale': 3}}, {'collation': {'bad': 1}},
        {'writeConcern': {}}, {'writeConcern': None}, {'$queryOptions': {'bad': 1}},
        {'hint': {'$natural': 0}}, {'hint': {'$natural': 2}}, {'hint': {'$natural': 1, 'x': 1}}]]
    commands += [{'count': 'rows', 'apiVersion': '1', 'apiStrict': strict, **options}
                 for strict, options in product([False, True], [{'mirrored': True}, {'fields': 1},
                     {'help': True}, {'help': 1}, {'help': 'yes'}, {'help': False},
                     {'help': True, 'foo': 1}, {'help': True, 'readConcern': 1}])]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.count_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'a': i} for i in range(5)])
            results = [reply(db, command) for command in commands]
            compare(results, expected, commands)
            expected = results
            connection.drop_database(db.name)
    print('count_parser', len(commands), 'passed', flush=True)
    return len(commands)


def count_queries(addresses, client):
    queries = [{}, {'_id': 1}, {'_id': {'$gte': 1}}, {'_id': {'$in': [0, 2, 6]}},
               {'a': 1}, {'a': None}, {'a': {'$gte': 1}}, {'a': {'$gt': 1, '$lt': 4}},
               {'a': {'$in': [1, 3]}}, {'a': {'$nin': [1, 3]}}, {'a': {'$exists': True}},
               {'a': {'$exists': False}}, {'a': {'$type': 'number'}}, {'a': {'$type': 'array'}},
               {'a': {'$elemMatch': {'$gte': 1, '$lt': 3}}}, {'a': {'$mod': [2, 1]}},
               {'a': 1, 'b': {'$gte': 2}}, {'$or': [{'a': 1}, {'a': 3}]},
               {'$expr': True}, {'$expr': False}, {'a': {'$in': []}},
               {'a': {'$lt': MaxKey()}}, {'a': {'$gte': MinKey()}}, {'a': Regex('^a')},
               {'$and': [{'_id': {'$gte': 1}}, {'$or': [{'_id': 1}, {'_id': 3}]}]}]
    hints = [None, '_id_', {'_id': 1}, {'$natural': 1}, {'$natural': -1}, 'candidate', {'a': 1, 'b': -1}, 'absent']
    counts = [{}, {'skip': 1}, {'skip': 2, 'limit': 2}, {'limit': -2}, {'skip': 100}, {'limit': 1}]
    commands = []
    for query, hint, options in product(queries, hints, counts):
        command = {'count': 'rows', 'query': query, **options}
        if hint is not None: command['hint'] = hint
        commands.append(command)
    total = 0
    for state in ['missing', 'empty', 'scalar', 'multikey', 'sparse', 'hidden', 'ambiguous']:
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                db = connection.count_queries
                connection.drop_database(db.name)
                if state != 'missing':
                    db.create_collection('rows')
                    if state != 'empty':
                        rows = [{'_id': i, 'a': i % 4, 'b': 10-i} for i in range(9)]
                        if state == 'multikey':
                            for row in rows: row['a'] = [row['a'], row['a']+3, row['a']]
                        rows += [{'_id': 9, 'b': 1}, {'_id': 10, 'a': None}, {'_id': 11, 'a': 'abc'}]
                        db.rows.insert_many(rows)
                    options = {state: True} if state in ['sparse', 'hidden'] else {}
                    db.rows.create_index([('a', 1), ('b', -1)], name='candidate', **options)
                    if state == 'ambiguous':
                        db.rows.create_index([('a', 1), ('b', -1)], name='alternative', sparse=True)
                results = [reply(db, command) for command in commands]
                compare(results, expected, [(state, c) for c in commands])
                expected = results
                connection.drop_database(db.name)
        total += len(commands)
        print('count_queries', state, len(commands), 'passed', flush=True)
    return total


def count_depth(addresses, client):
    from insert_growth_cases import sequence_database
    from wire_depth_cases import nested
    queries = [{}, {'p': 1}, {'p': {'$gt': 0}}, {'p': {'$in': [0, 1]}},
               {'v': {'$type': 'javascriptWithScope'}}, {'v': {'$gte': Code('w', {})}},
               {'v': {'$lt': MaxKey()}}, {'v': {'$gte': MinKey()}},
               {'p': {'$lt': 1}}, {'p': {'$ne': 1}}]
    total = 0
    for pattern in [{'v': 1}, {'v': -1}, {'p': 1, 'v': 1}, {'p': -1, 'v': -1}, {'v': 1, 'p': -1}]:
        commands = [{'count': 'rows', 'query': query, 'hint': hint, **options}
                    for query, hint, options in product(queries, ['_id_', 'candidate', {'$natural': 1}],
                        [{}, {'limit': 1}, {'skip': 1}, {'skip': 1, 'limit': 1}])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection, sequence_database(address, 'count_depth') as wire:
                db = connection.count_depth
                connection.drop_database(db.name)
                assert wire.command({'insert': 'rows', 'documents': [{'_id': i, 'p': i, 'v': nested('scope', 100 if i == 1 else 99, 1)} for i in range(3)]})['n'] == 3
                db.command({'createIndexes': 'rows', 'indexes': [{'key': pattern, 'name': 'candidate'}]})
                results = [reply(db, command) for command in commands]
                compare(results, expected, [(pattern, c) for c in commands])
                expected = results
                connection.drop_database(db.name)
        total += len(commands)
        print('count_depth', pattern, len(commands), 'passed', flush=True)
    return total


def count_uuid_and_driver(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.count_uuid
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i} for i in range(5)])
            uuid = next(db.list_collections(filter={'name': 'rows'}))['info']['uuid']
            commands = [{'count': uuid}, {'count': uuid, 'query': {'_id': {'$gt': 2}}},
                        {'count': uuid, 'hint': '_id_', 'skip': 2, 'limit': 1},
                        {'count': Binary(bytes(16), 4)}, {'count': Binary(bytes(16), 4), 'foo': 1}]
            results = [reply(db, command) for command in commands]
            results += [db.rows.estimated_document_count(), db.missing.estimated_document_count(),
                        db.rows.estimated_document_count(comment='driver count')]
            db.rows.rename('renamed')
            results += [reply(db, {'count': uuid}), reply(db, {'count': 'rows'})]
            db.renamed.drop()
            results += [reply(db, {'count': uuid})]
            compare(results, expected, list(range(len(results))))
            expected = results
            connection.drop_database(db.name)
    print('count_uuid_and_driver', len(expected), 'passed', flush=True)
    return len(expected)


def count_trials(addresses, client):
    from itertools import groupby
    from secondary_trial_cases import trial_fixture_cases
    total = 0
    for _, cases in groupby(trial_fixture_cases(), key=lambda case: case['group']):
        cases = list(cases)
        definition = cases[0]
        commands = [{'count': 'rows', 'query': case['query'], 'hint': 'candidate', **options}
                    for case, options in product(cases, [{}, {'limit': 1}, {'limit': 102},
                                                        {'skip': 1, 'limit': 2}, {'skip': 102}])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                db = connection.count_trials
                connection.drop_database(db.name)
                db.rows.insert_many(definition['documents'])
                db.rows.create_index(list(definition['pattern'].items()), name='candidate')
                actual = [reply(db, command) for command in commands]
                compare(actual, expected, [(definition['group'], c) for c in commands])
                expected = actual
                connection.drop_database(db.name)
        total += len(commands)
    print('count_trials', total, 'passed', flush=True)
    return total


def count_trial_errors(addresses, client):
    total = 0
    options = [{}, {'limit': 1}, {'limit': 2}, {'limit': 101}, {'limit': 102},
               {'skip': 1, 'limit': 1}, {'skip': 102, 'limit': 1}, {'skip': 500}]
    for direction, bad in product([1, -1], [0, 99, 100, 101, 102, 239, None]):
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                db = connection.count_trial_errors
                connection.drop_database(db.name)
                db.rows.insert_many([{'_id': i, 'a': [1, 10], 'b': i, 'payload': 'bad' if i == bad else []}
                                     for i in range(240)])
                db.rows.create_index([('a', direction), ('b', -direction)], name='candidate')
                expression = {'$expr': {'$eq': [{'$size': '$payload'}, 0]}}
                identifier = {'$and': [{'_id': {'$gte': 0}},
                    {'$or': [{'_id': {'$lt': 120}}, {'_id': {'$gte': 120}}]}]}
                queries = [expression, {'a': {'$lt': 2, '$gt': 8}, **expression},
                           identifier, {'$and': [identifier, expression]}]
                commands = [{'count': 'rows', 'query': query, 'hint': hint, **option}
                            for query, hint, option in product(queries, ['candidate', '_id_', {'$natural': 1}], options)]
                actual = [reply(db, command) for command in commands]
                compare(actual, expected, [(direction, bad, c) for c in commands])
                expected = actual
                connection.drop_database(db.name)
        total += len(commands)
    print('count_trial_errors', total, 'passed', flush=True)
    return total


def count_exact_depth(addresses, client):
    from insert_growth_cases import sequence_database
    from wire_depth_cases import nested
    conditions = [None, {'$eq': None}, {'$ne': None}, {'$in': [None, 1]}, {'$exists': True},
                  {'$exists': False}, {'$type': 'null'}, {'$type': 'number'}, {'$type': 'int'},
                  {'$type': 'bool'}, {'$type': 'string'}, {'$type': ['string', 'symbol']},
                  {'$type': 'array'}, {'$eq': 1}, {'$ne': 1}, {'$gte': MinKey()}, {'$lt': MaxKey()}]
    total = 0
    for value in [None, [], [None], [1, 2], 1, True, 'abc', Code('x', {})]:
        expected = None
        for address in reversed(addresses):
            with client(address) as connection, sequence_database(address, 'count_exact_depth') as wire:
                db = connection.count_exact_depth
                connection.drop_database(db.name)
                assert wire.command({'insert': 'rows', 'documents': [{'_id': 1, 'p': value, 'v': nested('scope', 100, 1)}]})['n'] == 1
                db.rows.create_index([('p', 1), ('v', -1)], name='candidate')
                commands = [{'count': 'rows', 'query': {'p': condition}, 'hint': 'candidate', **options}
                            for condition, options in product(conditions, [{}, {'limit': 1}, {'skip': 1}])]
                actual = [reply(db, command) for command in commands]
                compare(actual, expected, [(value, c) for c in commands])
                expected = actual
                connection.drop_database(db.name)
        total += len(commands)
    print('count_exact_depth', total, 'passed', flush=True)
    return total


def count_identifier_depth(addresses, client):
    from insert_growth_cases import sequence_database
    from wire_depth_cases import nested
    queries = [{}, {'_id': {'$type': 'javascriptWithScope'}}, {'_id': {'$gte': Code('w', {})}},
               {'_id': {'$lt': MaxKey()}}, {'_id': {'$gte': MinKey()}}, {'p': 1},
               {'_id': {'$ne': 1}}, {'_id': {'$nin': [0, 1]}}, {'_id': {'$in': [0, 1]}},
               {'_id': {'$exists': True}}]
    commands = []
    for query, hint, options in product(queries, [None, '_id_', {'$natural': 1}], [{}, {'skip': 1}, {'limit': 1}]):
        command = {'count': 'rows', 'query': query, **options}
        if hint is not None: command['hint'] = hint
        commands.append(command)
    expected = None
    for address in reversed(addresses):
        with client(address) as connection, sequence_database(address, 'count_identifier_depth') as wire:
            db = connection.count_identifier_depth
            connection.drop_database(db.name)
            assert wire.command({'insert': 'rows', 'documents': [{'_id': nested('scope', 100, 1), 'p': 1}]})['n'] == 1
            actual = [reply(db, command) for command in commands]
            compare(actual, expected, commands)
            expected = actual
            connection.drop_database(db.name)
    print('count_identifier_depth', len(commands), 'passed', flush=True)
    return len(commands)
