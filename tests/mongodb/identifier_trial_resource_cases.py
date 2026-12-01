"""Trial-result size, projection and deferred-error checks against the server."""
from hashlib import sha256
from itertools import product

from bson import BSON, Code, Decimal128, Int64, Regex
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_or_cases import command


UNION = {'$or': [{'_id': {'$gte': 4, '$lt': 6}},
                 {'_id': {'$gt': 6, '$lt': 10}}]}
TRIAL = {'$and': [UNION, {'_id': {'$lt': 10}}]}


def trace(db, opening, update, ordered=False):
    result = reply(db, opening)
    observed, documents, changed = [], [], False
    while result[0] == 'ok':
        _, cursor, rows = result
        encoded = [BSON.encode(row) for row in rows]
        signatures = [(len(row), sha256(row).hexdigest()) for row in encoded]
        observed.append((bool(cursor['id']), signatures if ordered else len(rows)))
        documents.extend(signatures)
        if not cursor['id']:
            break
        if not changed:
            db.rows.update_many({}, {'$set': update})
            changed = True
        result = reply(db, continuation(cursor, 1))
    if result[0] == 'error':
        observed.append(result)
    if not ordered:
        observed.append(sorted(documents))
    return observed


def identifier_trial_resource_cases(addresses, client):
    variants = [('find', 'pair'), ('find', 'array'), ('find', 'late_error'),
                ('aggregate', 'pair'), ('aggregate', 'array'),
                ('aggregate', 'late_error'), ('aggregate', 'shrink')]
    cases = list(product(variants, [False, True], [0, 1], [-64, 1024, 16384, 32768]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            actual = []
            for index, ((kind, shape), trial, first, extra) in enumerate(cases):
                db = connection[f'identifier_trial_resource_{index}']
                value = 'x' * ((16 * 1024 * 1024 + extra - 21) // 2)
                db.rows.insert_many([{'_id': n, 'value': value} for n in [1, 5, 9]])
                projection = {'_id': 0, 'a': '$value', 'b': '$value'}
                if shape in ['array', 'shrink']:
                    projection = {'_id': 0, 'a': ['$value', '$value']}
                if shape == 'late_error':
                    projection['z'] = {'$size': '$value'}
                opening = command(TRIAL if trial else UNION, kind, first,
                                  hint='_id_', projection=projection)
                if shape == 'shrink':
                    opening['pipeline'] += [{'$unwind': '$a'},
                                            {'$project': {'a': {'$cond': [{'$eq': ['$a', 'updated']}, 'after', 'before']}}}]
                actual.append(trace(db, opening, {'value': 'updated'}))
                connection.drop_database(db.name)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_trial_resources: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def identifier_trial_projection_cases(addresses, client):
    projections = [
        {}, {'_id': 0}, {'items': 1, 'nested.x': 1}, {'nested.x': 0},
        {'items': {'$slice': [1, 2]}}, {'nested.x': {'$slice': 1}},
        {'items': {'$elemMatch': {'$gte': 2}}}, {'nested': {'$elemMatch': {'x': 2}}},
        {'items.$': 1}, {'nested.x.$': 1},
        {'items': {'$slice': 1}, 'copy': '$nested'},
        {'items': {'$elemMatch': {'$gte': 2}}, 'copy': '$nested'},
        {'nested.x': {'$literal': 7}, 'nested.y': 1},
        {'nested.y': 1, 'nested.x': {'$literal': 7}},
        {'copy': '$$ROOT'}, {'copy': ['$items', '$missing', '$value']},
    ]
    cases = list(product(range(len(projections)), [False, True],
                         [None, {'_id': 1}, {'_id': -1}], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            actual = []
            for index, (projection, position, sort, first) in enumerate(cases):
                db = connection[f'identifier_trial_projection_{index}']
                db.rows.insert_many([
                    {'_id': n, 'items': [1, 2, 3],
                     'nested': [1, {'x': [1, 2, 3], 'y': 4}, [{'x': [4, 5, 6]}]],
                     'value': {'decimal': Decimal128('1.00'), 'long': Int64(2),
                               'regex': Regex('x', 'mi'), 'code': Code('x', {'v': 1})}}
                    for n in [1, 5, 9]])
                query = {'$and': [TRIAL, {'items': 2}]} if position else TRIAL
                opening = command(query, 'find', first, sort, '_id_',
                                  projection=projections[projection])
                actual.append(trace(db, opening, {'items': [4, 5], 'nested': [], 'value': 'updated'},
                                    ordered=sort is not None))
                connection.drop_database(db.name)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_trial_projections: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
