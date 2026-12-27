"""Stable API cursor contracts, rejected continuations and cross-connection retry."""
from itertools import product

from bson import BSON, Int64
from pymongo.errors import OperationFailure

from aggregate_cases import compare
from cursor_batch_cases import continuation
from cursor_resource_cases import wire_database


TRIAL = {'$and': [
    {'$or': [{'_id': {'$gte': 4, '$lt': 6}}, {'_id': {'$gt': 6, '$lt': 10}}]},
    {'_id': {'$lt': 10}},
]}
KINDS = ['find', 'aggregate', 'listCollections', 'listIndexes',
         'find_sorted', 'aggregate_sorted', 'find_trial', 'aggregate_trial']


def api_options():
    result = [{}]
    for strict, deprecated in product([None, False, True], repeat=2):
        api = {'apiVersion': '1'}
        if strict is not None:
            api['apiStrict'] = strict
        if deprecated is not None:
            api['apiDeprecationErrors'] = deprecated
        result.append(api)
    return result


def opening(kind):
    if kind.startswith('find'):
        command = {'find': 'rows', 'batchSize': 0}
        if kind == 'find_sorted':
            command['sort'] = {'value': 1}
        if kind == 'find_trial':
            command['filter'] = TRIAL
        return command
    if kind.startswith('aggregate'):
        stages = []
        if kind == 'aggregate_sorted':
            stages.append({'$sort': {'value': 1}})
        if kind == 'aggregate_trial':
            stages.append({'$match': TRIAL})
        return {'aggregate': 'rows', 'pipeline': stages, 'cursor': {'batchSize': 0}}
    if kind == 'listCollections':
        return {'listCollections': 1, 'cursor': {'batchSize': 0}}
    return {'listIndexes': 'rows', 'cursor': {'batchSize': 0}}


def capture(db, command, kind):
    try:
        result = db.command(command)
    except OperationFailure as error:
        status = ('error', error.code, error.details.get('codeName'))
        # The new error includes the presence and value of each API field.
        return status + (error.details.get('errmsg'),) if error.code == 347 else status
    cursor = result['cursor']
    rows = cursor.get('nextBatch', cursor.get('firstBatch', []))
    if kind == 'listCollections':
        rows = [{'name': row['name'], 'type': row['type']} for row in rows]
    encoded = [BSON.encode(row) for row in rows]
    if not kind.endswith('_sorted'):
        encoded.sort()
    return ('ok', bool(cursor['id']), encoded)


def insert_rows(db):
    db.rows.insert_many([{'_id': n, 'value': value}
                         for n, value in [(1, 3), (5, 2), (9, 1)]])


def cursor_api_cases(addresses, client):
    cases = list(product(KINDS, api_options(), api_options()))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as creator:
            for index, (kind, create_api, more_api) in enumerate(cases):
                db = creator[f'cursor_api_contract_{index}']
                insert_rows(db)
                with wire_database(address, db.name) as origin, wire_database(address, db.name) as reader:
                    # Field order and unrelated comments do not change the contract.
                    command = opening(kind) | dict(reversed(list(create_api.items())))
                    cursor = origin.command(command | {'comment': 'opening'})['cursor']
                    assert cursor['id'] and cursor['firstBatch'] == [], (cases[index], cursor)
                    more = continuation(cursor, 10)
                    result = capture(reader, more | more_api | {'comment': 'continuation'}, kind)
                    trace = [result]
                    if result[0] == 'error':
                        trace.append(capture(reader, more | create_api, kind))
                    actual.append(trace)
                creator.drop_database(db.name)
        compare(actual, expected, cases)
        expected = actual
    print(f'cursor_api_contracts: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)


def cursor_api_precedence_cases(addresses, client):
    api = {'apiVersion': '1', 'apiStrict': False, 'apiDeprecationErrors': True}
    variants = ['mismatch', 'missing_deprecation', 'invalid_version', 'invalid_strict',
                'wrong_collection', 'wrong_database', 'unknown_cursor', 'id_type',
                'bad_batch', 'empty_collection']
    cases = list(product(KINDS[:4], variants))
    expected = None
    for address in reversed(addresses):
        actual = []
        with client(address) as creator:
            for index, (kind, variant) in enumerate(cases):
                db = creator[f'cursor_api_precedence_{index}']
                insert_rows(db)
                with wire_database(address, db.name) as origin, wire_database(address, db.name) as reader, \
                        wire_database(address, db.name + '_other') as wrong_database:
                    cursor = origin.command(opening(kind) | api)['cursor']
                    command, destination = continuation(cursor, 10), reader
                    if variant == 'missing_deprecation':
                        command |= {'apiVersion': '1', 'apiStrict': False}
                    elif variant == 'invalid_version':
                        command['apiVersion'] = '2'
                    elif variant == 'invalid_strict':
                        command |= {'apiVersion': '1', 'apiStrict': 1}
                    elif variant == 'wrong_collection':
                        command['collection'] = 'other'
                    elif variant == 'wrong_database':
                        destination = wrong_database
                    elif variant == 'unknown_cursor':
                        command['getMore'] = Int64(0)
                    elif variant == 'id_type':
                        command['getMore'] = 1
                    elif variant == 'bad_batch':
                        command['batchSize'] = -1
                    elif variant == 'empty_collection':
                        command['collection'] = ''
                    result = capture(destination, command, kind)
                    retry = capture(reader, continuation(cursor, 10) | api, kind)
                    actual.append([result, retry])
                creator.drop_database(db.name)
        compare(actual, expected, cases)
        expected = actual
    print(f'cursor_api_precedence: {len(cases)} reference comparisons passed', flush=True)
    return len(cases)
