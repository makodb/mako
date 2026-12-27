"""Membership normalization before identifier candidate-plan enumeration."""
from itertools import product

from bson import BSON, Decimal128, Int64
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_or_cases import command


def identifier_membership_cases(addresses, client):
    common = [
        {'$or': [{'_id': 5}, {'_id': 9}]},
        {'_id': {'$in': [5, 9]}},
        {'$or': [{'$or': [{'_id': 5}, {'_id': 5.0}]}, {'_id': Int64(9)}]},
        {'$or': [{'_id': Decimal128('5.00')}, {'_id': Int64(5)}, {'_id': 9}]},
        {'$and': [{'$or': [{'_id': {'$in': [5, 5.0]}}, {'_id': 9}]}]},
        {'$or': [{'_id': 9}, {'_id': 5}, {'_id': Decimal128('9.0')}]},
    ]
    union = {'$or': [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gt': 6, '$lt': 10}}]}
    cases = list(product(range(len(common)), ['find', 'aggregate'],
                         [None, {'_id': 1}, {'_id': -1}], [0, 1], [0, 1],
                         [None, 1], [None, '_id_']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, case in enumerate(cases):
                form, kind, sort, first, skip, limit, hint = case
                db = connection[f'identifier_membership_{index}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in [1, 4, 5, 7, 9, 11]])
                query = {'$and': [union, common[form]]}
                result = reply(db, command(query, kind, first, sort, hint, skip, limit))
                observed, documents, changed = [], [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    encoded = [BSON.encode(row) for row in rows]
                    observed.append((bool(cursor['id']), encoded if sort else len(rows)))
                    documents.extend(encoded)
                    if not cursor['id']:
                        break
                    if not changed:
                        db.rows.update_many({}, {'$set': {'value': 'updated'}})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error':
                    observed.append(result)
                if sort is None:
                    observed.append(sorted(documents))
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_membership: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
