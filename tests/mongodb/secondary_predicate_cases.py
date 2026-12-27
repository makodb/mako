"""Multikey candidate predicates and FETCH filtering across BSON values."""
from itertools import product
from bson import Decimal128, Int64, MinKey, MaxKey, Regex
from aggregate_cases import compare
from cursor_batch_cases import trace


def definitions():
    values = [-1, 0, 1, 2, 5, 9, None, [], [1], [1, 2], {'x': 1}, 'ab', 'ac',
              'zé', 'é', Regex('ab', 'i'), True, False, MinKey(), MaxKey(), Int64(2),
              2.5, Decimal128('3'), float('nan')]
    pairs = [
        [{'$gt': 3}, {'$mod': [2, 0]}],
        [{'$mod': [2, 0]}, {'$mod': [3, 1]}],
        [{'$type': 'number'}, {'$gt': 3}],
        [{'$type': 'int'}, {'$lt': 6}],
        [{'$type': 'array'}, {'$gt': 3}],
        [{'$type': 'null'}, {'$exists': True}],
        [{'$eq': None}, {'$gt': 3}],
        [{'$ne': 1}, {'$gt': 3}],
        [{'$nin': [None, []]}, {'$lt': 5}],
        [{'$nin': [1, 9]}, {'$gt': 3}],
        [{'$exists': False}, {'$lte': 9}],
        [{'$regex': '^a'}, {'$regex': 'b'}],
        [{'$regex': 'a'}, {'$gt': 'aa'}],
        [{'$in': ['ab', Regex('^x')]}, {'$ne': 'ac'}],
        [{'$all': [None, 'ab']}],
        [{'$eq': [1, 2]}, {'$gt': 0}],
        [{'$gte': MinKey()}, {'$lt': 5}],
        [{'$lt': MaxKey()}, {'$gte': 0}],
        [{'$type': ['number', 'string']}, {'$ne': 1}],
        [{'$type': 'bool'}, {'$exists': True}],
        [{'$type': 'object'}, {'$ne': None}],
        [{'$type': 'undefined'}, {'$type': 'array'}],
        [{'$type': 'minKey'}, {'$exists': True}],
        [{'$type': 'maxKey'}, {'$exists': True}],
        [{'$lt': 5}, {'$gt': 1}, {'$not': {'$mod': [3, 1]}}],
        [{'$lt': 5}, {'$gt': 1}, {'$bitsAllSet': [0]}],
        [{'$regex': '^a'}, {'$regex': '^a'}, {'$ne': 'z'}],
        [{'$mod': [2, 0]}, {'$mod': [2, 0]}, {'$gte': 1}],
        [{'$in': [None, [], Regex('^a')]}, {'$exists': True}],
        [{'$not': {'$in': [None, 1]}}, {'$lt': 5}, {'$gt': 0}],
        [{'$elemMatch': {'$gt': 0, '$mod': [2, 0]}}, {'$lt': 5}],
        [{'$elemMatch': {'$gt': 0, '$type': 'int'}}, {'$lt': 5}],
        [{'$elemMatch': {'$regex': 'a', '$type': 'string'}}, {'$gt': 'aa'}],
        [{'$elemMatch': {'$type': 'bool', '$ne': False}}, {'$exists': True}],
        [{'$elemMatch': {'$ne': None, '$lt': 5}}, {'$gt': 3}],
        [{'$elemMatch': {'$nin': [1, 9], '$gt': 0}}, {'$lt': 5}],
        [{'$elemMatch': {'$gt': 0, '$bitsAllSet': [0]}}, {'$lt': 5}, {'$gt': 3}],
        [{'$elemMatch': {'$gt': 0, '$not': {'$regex': '^x'}}}, {'$lt': 5}, {'$gt': 3}],
        [{'$elemMatch': {'$gt': 0, '$not': {'$mod': [2, 0]}}}, {'$lt': 5}, {'$gt': 3}],
        [{'$elemMatch': {'$gt': 0, '$not': {'$type': 'string'}}}, {'$lt': 5}, {'$gt': 3}],
    ]
    for nested, leading, trailing in product([False, True], [1, -1], [1, -1]):
        path = 'a.x' if nested else 'a'
        documents = []
        for i, value in enumerate(values):
            array = [value, values[(i + 7) % len(values)]]
            documents.append({'_id': i, 'a': [{'x': item, 'y': i % 3} for item in array] if nested else array,
                              'b': i % 5, 'tag': i % 2})
        documents.extend([{'_id': 24, 'b': 1}, {'_id': 25, 'a': None, 'b': 2},
                          {'_id': 26, 'a': [], 'b': 3}])
        queries = [{'$and': [{path: part} for part in pair]} for pair in pairs]
        queries += [{'$and': [{path: {'$lt': 5}}, {path: {'$gt': 1}}, {'tag': condition}]}
                    for condition in [{'$mod': [2, 0]}, {'$type': 'int'}, {'$ne': 0}, {'$not': {'$in': [0]}}]]
        queries += [{'$and': [query, {'b': bound}]} for query in list(queries)
                    for bound in [2, {'$in': [1, 3]}]]
        yield {'group': int(nested) * 4 + int(leading < 0) * 2 + int(trailing < 0),
               'documents': documents, 'pattern': {path: leading, 'b': trailing}, 'queries': queries}


def secondary_predicate_cases(addresses, client):
    total = 0
    for definition in definitions():
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate', 'projection': {'_id': 1},
                     'batchSize': first, 'skip': skip, 'limit': limit}
                    for query, first, skip, limit in product(definition['queries'], [0, 1], [0, 1], [0, 2])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_predicate_trials
                database.rows.insert_many(definition['documents'])
                database.rows.create_index(list(definition['pattern'].items()), name='candidate')
                actual = [trace(database, command, 3) for command in commands]
                compare(actual, expected, [(definition['group'], command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_predicate_cases', total, 'passed', flush=True)
    return total
