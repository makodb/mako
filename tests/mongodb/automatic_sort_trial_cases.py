"""Pending automatic sorted alternatives, cache phases and sparse eligibility."""
from itertools import product
from aggregate_cases import compare
from find_error_cases import trace
from automatic_sort_cases import opening


def automatic_sort_competing(addresses, client):
    cases = list(product(['find', 'aggregate'], ['identifier', 'multikey', 'two_indexes', 'sparse'],
                         ['query', 'projection'], [0, 1, 101], [1, 90, 150], [0, 2]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, shape, mode, batch, bad, warm in cases:
                db = connection.automatic_sort_competing; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': i, 'k': [i, i + 200] if shape == 'multikey' else i,
                                      'm': i % 2, 'n': 1} for i in reversed(range(1, 151))])
                db.rows.create_index('k', name='candidate', **({'sparse': True} if shape == 'sparse' else {}))
                if shape == 'two_indexes': db.rows.create_index([('k', 1), ('m', 1)], name='alternative')
                query = {'_id': {'$gt': 0}} if shape == 'identifier' else ({'k': {'$gte': 1}} if shape in ['multikey', 'sparse'] else {})
                expression = {'$divide': [1, '$n']}
                if mode == 'query': query = {'$and': [query, {'$expr': {'$gt': [expression, 0]}}]}
                projection = {'_id': 1, **({'r': expression} if mode == 'projection' else {})}
                for _ in range(warm):
                    result = db.command(opening(kind, query, {'k': 1}, projection, 1000))
                    assert not result['cursor']['id']
                db.rows.update_one({'_id': bad}, {'$set': {'n': 0}})
                actual.append(trace(db, opening(kind, query, {'k': 1}, projection, batch)))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)
