"""Warm identifier plans, changed parameters, and projection dependencies."""
from itertools import product

from bson import BSON
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_or_cases import command


def query(intervals):
    return {'$and': [{'$or': [{'_id': {'$gte': a, '$lt': b}} for a, b in intervals]},
                     {'_id': {'$lte': 300}}]}


def identifier_cache_cases(addresses, client):
    cases = list(product(['find', 'aggregate'], ['same', 'parameters', 'limit', 'projection'],
                         [None, {'_id': 1}, {'_id': -1}], [0, 1, 2, 3], [0, 1], [None, '_id_']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            actual = []
            for index, (kind, shape, sort, warm, first, hint) in enumerate(cases):
                db = connection[f'identifier_cache_{index}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in range(1, 301)])
                warm_query = query([(1, 151), (152, 301)])
                current_query = query([(100, 140), (150, 301)]) if shape == 'parameters' else warm_query
                warm_projection = {'value': 1} if shape == 'projection' else None
                current_projection = {'renamed': '$value'} if shape == 'projection' else None
                warm_kind = ('aggregate' if kind == 'find' else 'find') if shape in ['parameters', 'projection'] else kind
                warming = command(warm_query, warm_kind, 0, sort, hint,
                                  limit=1 if shape == 'limit' else None,
                                  projection=warm_projection)
                for _ in range(warm):
                    result = reply(db, warming)
                    while result[0] == 'ok' and result[1]['id']:
                        result = reply(db, continuation(result[1], 1000))
                    assert result[0] == 'ok', (cases[index], result)
                result = reply(db, command(current_query, kind, first, sort, hint,
                                           projection=current_projection))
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
                connection.drop_database(db.name)
            compare(actual, expected, cases)
            expected = actual
    print(f'identifier_cache: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
