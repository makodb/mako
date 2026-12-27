"""Clear warm plans before or during a query, then mutate between cursor batches."""
from itertools import product

from bson import BSON
from aggregate_cases import compare, reply
from cursor_batch_cases import continuation
from identifier_cache_cases import query
from identifier_or_cases import command


def clear_command(mode, predicate, sort):
    result = {'planCacheClear': 'rows', 'maxTimeMS': 60000}
    if mode in ['none', 'all']:
        return result
    result |= {'query': predicate, 'projection': {'value': 1}}
    if sort:
        result['sort'] = sort
    if mode == 'renamed':
        result['projection'] = {'renamed': '$value'}
    elif mode == 'other_query':
        result['query'] = {'different': 1}
    elif mode == 'other_sort':
        result['sort'] = {'different': 1}
    elif mode == 'other_projection':
        result['projection'] = {'different': 1}
    elif mode == 'other_collection':
        result['planCacheClear'] = 'other'
    elif mode == 'natural':
        result['sort'] = {'$natural': 1}
    elif mode == 'simple':
        result['collation'] = {'locale': 'simple'}
    return result


def plan_cache_clear_lifetime_cases(addresses, client):
    modes = ['none', 'all', 'same', 'renamed', 'other_query', 'other_sort',
             'other_projection', 'other_collection', 'natural', 'simple']
    cases = list(product(['find', 'aggregate'], [None, {'_id': 1}, {'_id': -1}],
                         modes, ['before_open', 'after_open'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address, socketTimeoutMS=60000) as connection:
            for index, (kind, sort, mode, when, first) in enumerate(cases):
                db = connection[f'plan_cache_clear_lifetime_{index}']
                db.rows.insert_many([{'_id': n, 'value': 'before'} for n in range(1, 301)])
                db.other.insert_one({'_id': 1})
                predicate = query([(1, 151), (152, 301)])
                api = {'apiVersion': '1', 'apiStrict': bool(index % 2)}
                def request(batch):
                    return command(predicate, kind, batch, sort, None,
                                   projection={'value': 1}) | api
                for _ in range(2):
                    result = reply(db, request(1000))
                    while result[0] == 'ok' and result[1]['id']:
                        result = reply(db, continuation(result[1], 1000) | api)
                    assert result[0] == 'ok', (cases[index], result)
                clear = clear_command(mode, predicate, sort)
                if when == 'before_open' and mode != 'none':
                    assert db.command(clear)['ok'] == 1, cases[index]
                result = reply(db, request(first))
                if when == 'after_open' and mode != 'none':
                    assert db.command(clear)['ok'] == 1, cases[index]
                trace, documents, changed = [], [], False
                while result[0] == 'ok':
                    _, cursor, rows = result
                    encoded = [BSON.encode(row) for row in rows]
                    trace.append((bool(cursor['id']), encoded if sort else len(rows)))
                    documents.extend(encoded)
                    if not cursor['id']:
                        break
                    if not changed:
                        db.rows.update_many({}, {'$set': {'value': 'updated'}})
                        changed = True
                    result = reply(db, continuation(cursor, 25) | api)
                if result[0] == 'error':
                    trace.append(result)
                if sort is None:
                    trace.append(sorted(documents))
                assert len(documents) == 299, (cases[index], result, len(documents))
                actual.append(trace)
                connection.drop_database(db.name)
        compare(actual, expected, cases)
        expected = actual
    print(f'plan_cache_clear_lifetimes: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
