"""Cursor API rejection order when the collection changes between batches."""
from itertools import product

from aggregate_cases import compare
from cursor_batch_cases import continuation
from cursor_resource_cases import wire_database
from cursor_api_cases import KINDS, capture, insert_rows, opening


def cursor_api_lifetime_cases(addresses, client):
    actions = ['unchanged', 'drop', 'rename', 'rename_back', 'database', 'replace']
    cases = list(product(KINDS[:4], actions, [False, True]))
    api = {'apiVersion': '1', 'apiStrict': True, 'apiDeprecationErrors': False}
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as creator:
            for index, (kind, action, mismatch) in enumerate(cases):
                db = creator[f'cursor_api_lifetime_{index}']
                insert_rows(db)
                with wire_database(address, db.name) as origin, wire_database(address, db.name) as reader:
                    cursor = origin.command(opening(kind) | api)['cursor']
                    if action in ['drop', 'replace']:
                        db.rows.drop()
                        if action == 'replace':
                            insert_rows(db)
                    elif action in ['rename', 'rename_back']:
                        db.rows.rename('moved')
                        if action == 'rename_back':
                            db.moved.rename('rows')
                    elif action == 'database':
                        creator.drop_database(db.name)
                    command = continuation(cursor, 10)
                    trace = [capture(reader, command | ({} if mismatch else api), kind)]
                    if trace[0][0] == 'error':
                        trace.append(capture(reader, command | api, kind))
                        if trace[-1][0] == 'error':
                            trace.append(capture(reader, command | api, kind))
                    actual.append(trace)
                creator.drop_database(db.name)
        compare(actual, expected, cases)
        expected = actual
    print(f'cursor_api_lifetimes: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
