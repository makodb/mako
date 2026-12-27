"""Sparse automatic sorted plan eligibility, missing fields and cursor reads."""
from itertools import product
from aggregate_cases import compare
from automatic_sort_cases import opening
from find_error_cases import trace

PATTERNS = [[('k', 1)], [('k', 1), ('n', 1)], [('n', 1), ('k', 1)]]
QUERIES = [{}, {'k': {'$gte': 1}}, {'k': None}, {'k': {'$ne': None}}, {'k': {'$ne': 2}},
           {'k': {'$exists': True}}, {'k': {'$exists': False}}, {'k': {'$in': [1, 2]}},
           {'k': {'$in': [None, 2]}}, {'k': {'$type': 'number'}}, {'k': {'$type': 'array'}},
           {'k': {'$elemMatch': {'$gt': 0}}}, {'n': 1}, {'n': {'$in': [0, 1]}},
           {'$and': [{'k': {'$exists': True}}, {'n': 1}]},
           {'$or': [{'k': 1}, {'n': 1}]}]


def automatic_sparse_selection(addresses, client):
    cases = list(product(['find', 'aggregate'], range(3), [False, True], range(len(QUERIES)), [1, -1], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, pattern, multikey, query, direction, batch in cases:
                db = connection.automatic_sparse_selection; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': 0, 'v': 0}, {'_id': 1, 'k': None, 'n': 0, 'v': 1},
                                     {'_id': 2, 'k': 1, 'n': 1, 'v': 2}, {'_id': 3, 'k': 2, 'n': 1, 'v': 3},
                                     {'_id': 4, 'k': [-1, 4] if multikey else 4, 'n': 0, 'v': 4},
                                     {'_id': 5, 'n': 1, 'v': 5}])
                db.rows.create_index(PATTERNS[pattern], name='candidate', sparse=True)
                actual.append(trace(db, opening(kind, QUERIES[query], {'k': direction}, {'_id': 1, 'v': 1}, batch),
                                    lambda: db.rows.update_many({}, {'$set': {'v': 99}})))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


PREDICATES = [
    {'$exists': True, '$eq': None}, {'$exists': True, '$in': [None, 1]},
    {'$exists': True, '$ne': 2}, {'$exists': True, '$nin': [None, 2]},
    {'$not': {'$eq': None}}, {'$not': {'$in': [None]}},
    {'$elemMatch': {'$eq': None}}, {'$elemMatch': {'$in': [None, 1]}},
    {'$elemMatch': {'$ne': None}}, {'$elemMatch': {'$exists': False}},
    {'$elemMatch': {'$gte': None, '$lte': None}},
    {'$gte': None}, {'$lte': None}, {'$gt': None}, {'$lt': None},
    {'$not': {'$gt': 2}},
    {'$nin': [None, None]}, {'$not': {'$in': [None, None]}}, {'$nin': []},
]


def automatic_sparse_predicates(addresses, client):
    cases = list(product(['find', 'aggregate'], [False, True], ['flat', 'dotted', 'object', 'nested'],
                         range(len(PREDICATES)), [None, 'candidate'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, multikey, form, predicate, hint, batch in cases:
                db = connection.automatic_sparse_predicates; connection.drop_database(db.name)
                values = [None, 0, 1, 2, 3] + ([[None, 1], [], [1, 2]] if multikey else [])
                rows = [{'_id': 0, 'v': 0}]
                for number, value in enumerate(values, 1):
                    content = {'k': value} if form == 'flat' else {
                        'a': [{'b': value}, {}] if form in ['object', 'nested'] else {'b': value}}
                    rows.append({'_id': number, 'v': number, **content})
                db.rows.insert_many(rows)
                path = 'k' if form == 'flat' else 'a.b'
                db.rows.create_index([(path, 1)], name='candidate', sparse=True)
                if form == 'object': query = {'a': {'$elemMatch': {'b': PREDICATES[predicate]}}}
                elif form == 'nested': query = {'a': {'$elemMatch': {'b': {'$elemMatch': PREDICATES[predicate]}}}}
                else: query = {path: PREDICATES[predicate]}
                command = opening(kind, query, {path: 1}, {'_id': 1, 'v': 1}, batch, hint=hint)
                actual.append(trace(db, command, lambda: db.rows.update_many({}, {'$set': {'v': 99}})))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)


def automatic_sparse_duplicates(addresses, client):
    queries = [{'k': None}, {'k': {'$exists': False}}, {'k': {'$in': [None, 2]}}, {'k': {'$ne': 2}}]
    cases = list(product(['find', 'aggregate'], range(len(queries)), [False, True], [1, -1], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for kind, query, sparse_first, direction, batch in cases:
                db = connection.automatic_sparse_duplicates; connection.drop_database(db.name)
                db.rows.insert_many([{'_id': 0, 'v': 0}, {'_id': 1, 'k': None, 'v': 1},
                                     {'_id': 2, 'k': 2, 'v': 2}, {'_id': 3, 'k': 3, 'v': 3}])
                for sparse in [sparse_first, not sparse_first]:
                    db.rows.create_index('k', name='sparse' if sparse else 'ordinary', sparse=sparse)
                actual.append(trace(db, opening(kind, queries[query], {'k': direction}, {'_id': 1, 'v': 1}, batch),
                                    lambda: db.rows.update_many({}, {'$set': {'v': 99}})))
                connection.drop_database(db.name)
            compare(actual, expected, cases); expected = actual
    return len(cases)
