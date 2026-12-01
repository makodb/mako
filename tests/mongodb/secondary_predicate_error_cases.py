"""FETCH predicate ordering and regex errors during cold secondary trials."""
from itertools import product
from aggregate_cases import compare
from cursor_batch_cases import trace


def secondary_predicate_errors(addresses, client):
    documents = [{'_id': i, 'a': [i - 10, i + 10], 'b': i % 2,
                  'r': 'a' if i < 3 else 'é', 'z': 1} for i in range(6)]
    residuals = [{}, {'z': 0}, {'z': 1}, {'z': {'$exists': False}},
                 {'z': {'$mod': [2, 0]}}, {'z': {'$type': 'string'}},
                 {'z': {'$bitsAllSet': [0]}}, {'z': {'$not': {'$in': [1]}}}]
    queries = []
    for residual, position in product(residuals, range(4)):
        terms = [{'a': {'$gt': 5}}, {'a': {'$lt': 0}}, residual]
        terms.insert(position, {'r': {'$regex': r'\C'}})
        queries.append({'$and': terms})
    total = 0
    for tail, leading, trailing in product(['b', 'r'], [1, -1], [1, -1]):
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate',
                     'projection': {'_id': 1}, 'batchSize': first, 'limit': limit, 'skip': skip}
                    for query, first, limit, skip in product(queries, [0, 1], [0, 1], [0, 1])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_predicate_errors
                database.rows.insert_many(documents)
                database.rows.create_index([('a', leading), (tail, trailing)], name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(tail, leading, trailing, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_predicate_errors', total, 'passed', flush=True)
    return total


def secondary_scoped_predicate_errors(addresses, client):
    documents = [{'_id': i, 'b': i % 2, 'a': [
        {'x': i - 10, 'r': 'a' if i < 3 else 'é', 'z': 1},
        {'x': i + 10, 'r': 'a' if i < 3 else 'é', 'z': 1}]} for i in range(6)]
    queries = []
    for residual, position in product([{}, {'z': 0}, {'z': {'$exists': False}},
                                       {'z': {'$mod': [2, 0]}}], range(3)):
        terms = [{'x': {'$gt': 5}}, residual]
        terms.insert(position, {'r': {'$regex': r'\C'}})
        queries.append({'$and': [{'a': {'$elemMatch': {'$and': terms}}}, {'a.x': {'$lt': 0}}]})
    total = 0
    for tail, leading, trailing in product(['b', 'a.r'], [1, -1], [1, -1]):
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate',
                     'projection': {'_id': 1}, 'batchSize': first, 'limit': limit}
                    for query, first, limit in product(queries, [0, 1], [0, 1])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_scoped_predicate_errors
                database.rows.insert_many(documents)
                database.rows.create_index([('a.x', leading), (tail, trailing)], name='candidate')
                actual = [trace(database, command, 2) for command in commands]
                compare(actual, expected, [(tail, leading, trailing, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_scoped_predicate_errors', total, 'passed', flush=True)
    return total
