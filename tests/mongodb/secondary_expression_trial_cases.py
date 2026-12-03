"""Computed FETCH residuals participate in hinted multikey plan trials."""
from itertools import product

from aggregate_cases import compare
from find_error_cases import trace


def secondary_expression_trials(addresses, client):
    expressions = [
        {'$gt': ['$n', 0]},
        {'$gt': [{'$divide': [1, '$n']}, 0]},
        {'$eq': [{'$mod': ['$_id', 3]}, 0]},
        {'$and': [{'$eq': ['$flag', 1]}, {'$gt': [{'$divide': [1, '$n']}, 0]}]},
        {'$eq': [{'$add': ['$n', '$b']}, 100]},
    ]
    cases = list(product(range(len(expressions)), ['find', 'aggregate'], [0, 1, 101],
                         [None, 120], [0, 7], [1, -1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (expression, kind, batch, limit, skip, direction) in enumerate(cases):
                db = connection[f'secondary_expression_trials_{index}']; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': i, 'a': [-i, i + 10], 'b': i,
                    'n': 0 if i == 90 else 1, 'flag': i % 2} for i in range(1, 151)])
                db.rows.create_index([('a', direction), ('b', 1)], name='candidate')
                query = {'$and': [{'a': {'$gt': 5, '$lt': 0}}, {'$expr': expressions[expression]}]}
                projection = {'_id': 1, 'r': '$n'}
                if kind == 'find':
                    command = {'find': 'rows', 'filter': query, 'projection': projection,
                               'hint': 'candidate', 'batchSize': batch, 'skip': skip}
                    if limit is not None: command['limit'] = limit
                else:
                    pipeline = [{'$match': query}, {'$skip': skip}]
                    if limit is not None: pipeline.append({'$limit': limit})
                    pipeline.append({'$project': projection})
                    command = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': 'candidate',
                               'cursor': {'batchSize': batch}}
                actual.append(trace(db, command, lambda: db.rows.update_many({}, {'$set': {'n': 2}})))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)
