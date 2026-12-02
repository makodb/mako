"""Raw BSON selection and initializer/input error ordering."""
from datetime import datetime, timezone
from itertools import product
import struct

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from group_bson_cases import raw_grouped
from group_n_cases import traced


def group_minmax_raw_order(addresses, client):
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
    sequences = [numbers, list(reversed(numbers)), numbers + [-2, 2],
                 numbers * 2, mixed, list(reversed(mixed)), mixed + numbers, numbers + mixed]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_minmax_raw_order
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
                for op, n, classic in product(['$minN', '$maxN'], [1, 2, 3, 5, 16, 17, 33, 100], [False, True]):
                    pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                        {'$group': {'_id': None, 'n': {op: {'n': n, 'input': '$v'}}}}]
                    results.append(raw_grouped(db, pipeline, None))
                    labels.append((sequence, op, n, classic))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_minmax_error_order(addresses, client):
    inputs = ['$v', '$missing', '$$REMOVE', {'$cond': [{'$eq': ['$v', 0]}, None, '$v']},
              {'$arrayElemAt': ['$v', 0]}]
    initializers = [2, '$missing', {'$isNumber': '$k'},
                    {'$cond': [{'$eq': ['$k', 2]}, False, 2]},
                    {'$cond': [{'$eq': ['$k', 2]}, '$$REMOVE', 2]},
                    {'$switch': {'branches': [{'case': {'$eq': ['$k', 1]}, 'then': 2}]}}]
    failing = initializers[-1]
    initializers += [{'$ifNull': ['$missing', failing]}, {'$cond': ['$k', failing, 2]},
                     {'$cmp': [failing, 1]},
                     {'$switch': {'branches': [{'case': {'$eq': ['$k', 2]}, 'then': 2}]}},
                     {'$switch': {'branches': [{'case': {'$eq': ['$k', 1]}, 'then': 1}], 'default': 2}}]
    sources = [[None, None], [0, 1], ['x', 1], [[], [2]]]
    cases = list(product(['$firstN', '$lastN', '$minN', '$maxN'], initializers, inputs, [False, True], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_minmax_error_order
            connection.drop_database(db.name)
            results, labels = [], []
            for source in sources:
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'k': 2, 'v': value} for i, value in enumerate(source)] + [{'_id': 2, 'k': 2}])
                for op, n, expression, classic, batch in cases:
                    pipeline = ([{'$set': {'unused': 1}}] if classic else []) + [
                        {'$group': {'_id': {'k': '$k'}, 'n': {op: {'n': n, 'input': expression}}}}]
                    results.append(traced(db, pipeline, batch=batch))
                    labels.append((source, op, n, expression, classic, batch))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)
