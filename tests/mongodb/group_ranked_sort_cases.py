"""Compound/array sort keys and unmodified BSON outputs for ranked groups."""
from datetime import datetime, timezone
from itertools import product
import struct
from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from group_bson_cases import raw_grouped
from group_cases import grouped
from group_ranked_cases import OPERATORS, ranked
import group_n_cases


def group_ranked_scalar_cursors(addresses, client):
    return group_n_cases.group_n_cursors(addresses, client, operators=['$top', '$bottom'], make=ranked)


def group_ranked_raw_order(addresses, client):
    numbers = [struct.unpack('<d', struct.pack('<Q', bits))[0] for bits in
               [0x7ff8000000000000, 0xfff8000000000000, 0x7ff8000000000001,
                0xfff8000000000002, 0x7ff0000000000001]]
    numbers += [Decimal128('NaN'), Decimal128('-NaN'), Decimal128('sNaN'),
                float('-inf'), -1, 0, Int64(0), 0., -0., Decimal128('-0.00'), 1, float('inf')]
    mixed = [MinKey(), None, -1, 0, 'x', '', {'a': 1}, {'a': Int64(1)}, {'b': 0},
             [], [None], [-1], [0], [Int64(0)], Binary(b'abc', 0), Binary(b'abc', 128),
             ObjectId('0123456789abcdef01234567'), False, True,
             datetime(2000, 1, 1, tzinfo=timezone.utc), Timestamp(1, 2), Regex('x', 'i'),
             Regex('a', ''), Code('x'), Code('x', {'a': 1}), MaxKey()]
    sequences = [numbers, list(reversed(numbers)), mixed, list(reversed(mixed)), mixed + numbers, numbers + mixed]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_raw_order
            connection.drop_database(db.name)
            results, labels = [], []
            for sequence, values in enumerate(sequences):
                db.rows.drop()
                rows = [RawBSONDocument(BSON.encode({'_id': i, 'v': value})) for i, value in enumerate(values)]
                i = len(rows)
                rows += [RawBSONDocument(BSON.encode({'_id': i, 'v': None}).replace(b'\x0av\0', b'\x06v\0')),
                         RawBSONDocument(BSON.encode({'_id': i+1, 'v': 'x'}).replace(b'\x02v\0', b'\x0ev\0')),
                         {'_id': i+2}]
                db.rows.insert_many(rows)
                for op, classic, sort, output in product(OPERATORS, [False, True],
                        [{'v': 1}, {'v': -1}, {'v': 1, '_id': 1}], ['$v', '$_id']):
                    for n in ([1, 3, 17, 100] if op.endswith('N') else [1]):
                        pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                            {'$group': {'_id': None, 'n': ranked(op, n, output, sort)}}]
                        results.append(raw_grouped(db, pipeline, None))
                        labels.append((sequence, op, n, classic, sort, output))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_ranked_array_keys(addresses, client):
    sources = [
        [{'a': [3, 1], 'b': 2}, {'a': [2, 4], 'b': 1}, {}, {'a': []}, {'a': None}],
        [{'a': [{'x': 2, 'y': 1}, {'x': 1, 'y': 5}]}, {'a': [{'x': 1, 'y': 2}]}],
        [{'a': [1, 2], 'b': [3, 4]}, {'a': [2], 'b': 0}],
        [{'a': [[3, 1], [2]]}, {'a': [[1, 2]]}, {'a': [[]]}],
        [{'a': [{'0': 9}, 1]}, {'a': {'0': 2}}],
        [{'a': {'x': [1, 3], 'y': [2, 4]}}, {'a': {'x': 2, 'y': 1}}],
        [{'a': [{'x': [2, 1], 'y': 2}]}, {'a': [{'x': [3], 'y': 1}]}],
    ]
    sorts = [{'a': 1}, {'a': -1}, {'a.x': 1}, {'a.0': 1}, {'a.0.x': 1},
             {'a': 1, 'b': 1}, {'a.x': 1, 'a.y': -1}, {'a.0': 1, 'a.1': -1},
             {'a.1.x': 1}]
    prefixes = [[], [{'$set': {'unused': 1}}], [{'$project': {'a': 1, 'b': 1}}],
                [{'$project': {'discarded': 0}}], [{'$set': {'b': '$a'}}]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_array_keys
            connection.drop_database(db.name)
            results, labels = [], []
            for source, rows in enumerate(sources):
                db.rows.drop()
                db.rows.insert_many([{'_id': i, **row} for i, row in enumerate(rows)])
                for op, sort, prefix, output in product(OPERATORS, sorts, prefixes, ['$_id', {'$literal': 'kept'}]):
                    pipeline = [{'$sort': {'_id': 1}}] + prefix + [
                        {'$group': {'_id': None, 'n': ranked(op, 2, output, sort)}}]
                    results.append(grouped(db, pipeline))
                    labels.append((source, op, sort, prefix, output))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_ranked_key_paths(addresses, client):
    sorts = [{'a.0': 1}, {'a.0': 1, '_id': 1}, {'a.0': 1, 'b': 1}, {'a.0': 1, 'b.0': 1},
             {'a.0': 1, 'a.x': 1}, {'a.0': 1, 'a.1': -1}, {'a.0.x': 1, 'a.0.y': -1},
             {'a.0': 1, 'meta': {'$meta': 'randVal'}}, {'meta': {'$meta': 'randVal'}, 'a.0': 1}]
    sources = [[{'a': [3, 1], 'b': 0}, {'a': [2, 4], 'b': 0}, {}, {'a': []}],
               [{'a': [{'0': 9}, 1], 'b': 0}, {'a': {'0': 2}, 'b': 0}],
               [{'a': [[3, 1], [2]], 'b': 0}, {'a': [[1, 2]], 'b': 0}, {'a': [[]], 'b': 0}],
               [{'a': [{'0': {'x': 2, 'y': 1}, 'x': 7}, {'0': {'x': 1, 'y': 5}}]},
                {'a': {'0': {'x': 1, 'y': 2}}}]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_key_paths
            connection.drop_database(db.name)
            results, labels = [], []
            for source, rows in enumerate(sources):
                db.rows.drop()
                db.rows.insert_many([{'_id': i, **row} for i, row in enumerate(rows)])
                for op, sort, classic in product(OPERATORS, sorts, [False, True]):
                    for n in ([0, 2, 100] if op.endswith('N') else [1]):
                        pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                            {'$group': {'_id': None, 'n': ranked(op, n, '$_id', sort)}}]
                        results.append(grouped(db, pipeline))
                        labels.append((source, op, sort, classic, n))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)
