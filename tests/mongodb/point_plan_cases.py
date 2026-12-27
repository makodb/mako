"""Eligibility for identifier lookup shortcuts and ordinary unique index plans."""
from datetime import datetime, timezone
from itertools import product
import struct
from bson import Binary, Code, DBRef, Decimal128, MinKey, MaxKey, ObjectId, Timestamp
from aggregate_cases import compare
from predicate_cases import raw_document
from bson import BSON, Regex
from cursor_batch_cases import trace


def typed_point_plans(addresses, client):
    values = [None, 1, 1.0, Decimal128('1'), float('nan'), Decimal128('NaN'), float('inf'),
              '', 'x', {'a': 1}, Binary(b'x'), ObjectId('00112233445566778899aabb'), True, False,
              MinKey(), MaxKey(), Timestamp(1, 2), datetime(2020, 1, 1, tzinfo=timezone.utc),
              Code('x'), Code('x', scope={'a': 1}), {'a': [1, 2]}, DBRef('target', 1, 'other')]
    cases = list(product(['find', 'aggregate'], range(len(values)), [False, True],
                         [None, {'_id': 1}, {'rank': 1}],
                         [None, {'_id': 1}, {'_id': 0, 'copy': '$_id'}],
                         [{}, '_id_', {'$natural': 1}], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.typed_point_plans
            for i, value in enumerate(values): db[f'c{i}'].insert_one({'_id': value, 'rank': 1})
            actual = []
            for kind, i, explicit, sort, projection, hint, batch in cases:
                query = {'_id': {'$eq': values[i]} if explicit else values[i]}
                if kind == 'find':
                    cmd = {'find': f'c{i}', 'filter': query, 'hint': hint, 'batchSize': batch}
                    if sort is not None: cmd['sort'] = sort
                    if projection is not None: cmd['projection'] = projection
                else:
                    pipeline = [{'$match': query}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    if projection is not None: pipeline.append({'$project': projection})
                    cmd = {'aggregate': f'c{i}', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': batch}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def point_sort_shortcuts(addresses, client):
    queries = [{'_id': None}, {'_id': {'$eq': None}}, {'_id': 1}, {'_id': {'$eq': 1}}]
    sorts = [{'a': 1, 'b': 1}, {'_id': 1}, {'rank': 1}, {f'k{i}': 1 for i in range(33)}]
    cases = list(product(['find', 'aggregate'], queries, sorts, [{}, '_id_', {'$natural': 1}],
                         [0, 1], [None, 1], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.point_sort_shortcuts
            db.rows.insert_many([{'_id': None, 'a': [1], 'b': [2], 'rank': 1},
                                 {'_id': 1, 'a': [1], 'b': [2], 'rank': 2}])
            actual = []
            for kind, query, sort, hint, skip, limit, first in cases:
                if kind == 'find':
                    cmd = {'find': 'rows', 'filter': query, 'sort': sort, 'hint': hint,
                           'skip': skip, 'batchSize': first}
                    if limit is not None: cmd['limit'] = limit
                else:
                    pipeline = [{'$match': query}, {'$sort': sort}]
                    if skip: pipeline.append({'$skip': skip})
                    if limit is not None: pipeline.append({'$limit': limit})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': first}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def other_point_types(addresses, client):
    elements = [(14, struct.pack('<i', 2)+b'x\0'),
                (12, struct.pack('<i', 3)+b'ns\0'+b'\0'*12)]
    filters = []
    for tag, payload in elements:
        filters.append(raw_document(bytes([tag])+b'_id\0'+payload))
        inner = raw_document(bytes([tag])+b'$eq\0'+payload)
        filters.append(raw_document(b'\x03_id\0'+inner.raw))
    for value in [[], [1], [None], Regex('x')]:
        filters += [{'_id': value}, {'_id': {'$eq': value}}]
    sorts = [None, {'_id': 1}, {'a': 1, 'b': 1}, {f'k{i}': 1 for i in range(33)}]
    cases = list(product(['find', 'aggregate'], range(len(filters)), sorts, [{}, '_id_'], [0, 1]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.other_point_types
            db.rows.insert_many([{'_id': None, 'a': [1], 'b': [2]}, {'_id': 1, 'a': [1], 'b': [2]}])
            tail = BSON.encode({'a': [1], 'b': [2]})[4:-1]
            for tag, payload in elements: db.rows.insert_one(raw_document(bytes([tag])+b'_id\0'+payload+tail))
            actual = []
            for kind, i, sort, hint, batch in cases:
                if kind == 'find':
                    cmd = {'find': 'rows', 'filter': filters[i], 'hint': hint, 'batchSize': batch}
                    if sort is not None: cmd['sort'] = sort
                else:
                    pipeline = [{'$match': filters[i]}]
                    if sort is not None: pipeline.append({'$sort': sort})
                    cmd = {'aggregate': 'rows', 'pipeline': pipeline, 'hint': hint, 'cursor': {'batchSize': batch}}
                actual.append(trace(db, cmd, 1))
            compare(actual, expected, cases)
            expected = actual
    return len(cases)


def point_plan_cases(addresses, client):
    total = 0
    for run in [typed_point_plans, point_sort_shortcuts, other_point_types]:
        count = run(addresses, client)
        print(f'{run.__name__}: {count} reference comparisons passed', flush=True)
        total += count
    return total
