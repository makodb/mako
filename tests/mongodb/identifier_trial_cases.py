"""Cold candidate-plan conformance for owned rows and output-stage timing.

Compare complete cursor traces and errors against the pinned server, including
initial batches of size zero. General Boolean rewrites and cache transitions
remain separate audits.
"""
from itertools import product

from bson import BSON
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_or_cases import command


def identifier_trial_cases(addresses, client):
    union = {'$or': [{'_id': {'$gte': 4, '$lt': 6}},
                     {'_id': {'$gt': 6, '$lt': 10}}]}
    queries = [union, {'$and': [union, {'_id': {'$lt': 10}}]}]
    projections = [None, {'_id': 1, 'value': 1}, {'items': 0},
                   {'_id': 0, 'computed': {'$cond': [{'$eq': ['$value', 10]}, 'before', 'after']}},
                   {'_id': 1, 'computed': {'$size': '$items'}}]
    cases = list(product(['find', 'aggregate'], range(2), range(5),
                         [None, {'_id': 1}, {'_id': -1}], [0, 1], [0, 1], [None, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, case in enumerate(cases):
                kind, query, projection, sort, first, skip, limit = case
                db = connection[f'identifier_trial_outputs_{index}']
                db.rows.insert_many([{'_id': n, 'value': 10, 'items': 0} for n in [1, 5, 9]])
                opening = command(queries[query], kind, first, sort, '_id_', skip,
                                  limit, projections[projection])
                result = reply(db, opening)
                observed, documents, changed = [], [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    encoded = [BSON.encode(row) for row in rows]
                    observed.append((bool(cursor['id']), encoded if sort else len(rows)))
                    documents.extend(encoded)
                    if not cursor['id']:
                        break
                    if not changed:
                        db.rows.update_many({}, {'$set': {'value': 20, 'items': [1]}})
                        changed = True
                    result = reply(db, continuation(cursor, 1))
                if result[0] == 'error':
                    observed.append(result)
                if sort is None:
                    observed.append(sorted(documents))
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_trial_outputs: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def identifier_trial_cardinality_cases(addresses, client):
    """Cold trials across the 101-result boundary and independent skip/limits."""
    cases = list(product(['dense', 'sparse', 'empty'], [None, {'_id': 1}, {'_id': -1}],
                         [0, 1], [0, 7], [None, 1, 17, 150], [None, '_id_']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=30000) as connection:
            actual = []
            for index, case in enumerate(cases):
                shape, sort, first, skip, limit, hint = case
                db = connection[f'identifier_trial_cardinality_{index}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in range(1, 301)])
                intervals = {'dense': [(1, 151), (152, 301)],
                             'sparse': [(250, 280), (290, 300)],
                             'empty': [(350, 380), (390, 400)]}[shape]
                union = {'$or': [{'_id': {'$gte': a, '$lt': b}} for a, b in intervals]}
                query = {'$and': [union, {'_id': {'$lte': 300}}]}
                result = reply(db, command(query, 'find', first, sort, hint, skip, limit))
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
                    result = reply(db, continuation(cursor, 25))
                if result[0] == 'error':
                    observed.append(result)
                if sort is None:
                    observed.append(sorted(documents))
                actual.append(observed)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_trial_cardinality: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
