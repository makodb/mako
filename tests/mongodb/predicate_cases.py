"""Type, modulo and bit predicates against the pinned reference server."""
from datetime import datetime
import struct

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from sort_cases import drain


def raw_document(elements):
    return RawBSONDocument(struct.pack('<i', len(elements) + 5) + elements + b'\0')


def predicate_cases(addresses, client):
    numbers = [Int64(-(2**63)), Int64(2**63-1), Int64(2**53+1), -9, -3, -2, -1,
               -0.0, 0, 1, 2, 3, 5, 9, 1.0, -1.0, 2.5, 3.9, -3.9, 5e-324,
               float(2**63), float(-(2**63)), float('nan'), float('inf'), float('-inf')]
    numbers += [Decimal128(value) for value in [
        '0', '-0', '1', '-1', '2.5', '3.9', '-3.9', '0.9', '-0.9', 'NaN', 'sNaN',
        'Infinity', '-Infinity', '1E-6176', '-1E-6176', '1E+6111',
        '9223372036854775807', '9223372036854775807.9', '9223372036854775808',
        '-9223372036854775808', '-9223372036854775808.9', '-9223372036854775809']]
    binaries = [Binary(value, subtype) for subtype in [0, 2, 128]
                for value in [b'', b'\0', b'\x05', b'\xff', b'\x08\0', b'\0'*9+b'\x80']]
    values = numbers + binaries + [None, True, False, '', '1', {}, {'b': 3}, {'b': [1, 3]},
                                  {'b': [[1]]}, {'0': 1}, [], [None], [1, 2.5], [[1]],
                                  [[1, 2.5], None], [{'b': 1}, {'b': 3}], [[{'b': 3}]],
                                  [1, {'0': 3}], [Binary(b'\x05')], [[], {}],
                                  datetime(2020, 1, 1), Timestamp(1, 2), Regex('x'),
                                  ObjectId('000000000000000000000001'), Code('x'),
                                  Code('x', {'x': 1}), MinKey(), MaxKey()]
    rows = [{'_id': 0}] + [{'_id': index+1, 'a': value} for index, value in enumerate(values)]
    # PyMongo normally decodes Undefined as None and Symbol as str. Insert their
    # wire representations and project only IDs when checking their BSON types.
    for tag, payload in [(6, b''), (14, struct.pack('<i', 2)+b'x\0'),
                         (12, struct.pack('<i', 3)+b'ns\0'+b'\0'*12)]:
        element = bytes([tag])+b'a\0'+payload
        rows.append(raw_document(BSON.encode({'_id': len(rows)})[4:-1] + element))
        array = raw_document(bytes([tag])+b'0\0'+payload)
        rows.append(raw_document(BSON.encode({'_id': len(rows)})[4:-1]+b'\x04a\0'+array.raw))
    types = ['number', 'double', 'string', 'object', 'array', 'binData', 'undefined',
             'objectId', 'bool', 'date', 'null', 'regex', 'dbPointer', 'javascript',
             'symbol', 'javascriptWithScope', 'int', 'timestamp', 'long', 'decimal',
             'minKey', 'maxKey', ['array', 'null'], ['int', 'double'], ['number', 'object'],
             ['undefined', 'null'], ['symbol', 'string'], 1.0, Decimal128('1.0')]
    types += list(range(1, 20)) + [-1, 127]
    moduli = [[2, 1], [-2, -1], [2, -1], [-2, 1], [3, 0], [2, 9], [1, 0], [-1, 0],
              [2.5, 1.5], [-2.9, -1.9], [Decimal128('2.5'), Decimal128('1.5')],
              [Decimal128('-2.9'), Decimal128('-1.9')], [Int64(-(2**63)), -1],
              [Int64(2**63-1), 0], [Decimal128('9223372036854775807.9'), 0],
              [Decimal128('-9223372036854775808.9'), 0]]
    masks = [0, 1, 5, 1.0, Decimal128('1'), Int64(2**63-1), [], [0], [1], [0, 2],
             [0, 0, 2], [31, 32], [63], [64], [79], [1000], [0, 63, 1000],
             [Int64(2**31-1)], [1.0], [Decimal128('1')]] + binaries
    operators = ['$bitsAllSet', '$bitsAllClear', '$bitsAnySet', '$bitsAnyClear']
    conditions = [{'$type': value} for value in types] + [{'$mod': value} for value in moduli]
    conditions += [{operator: value} for operator in operators for value in masks]
    queries = [{path: condition} for path in ['a', 'a.0', 'a.b', 'a.0.b'] for condition in conditions]
    for condition in ([{'$type': value} for value in ['number', 'array', 'null', 'undefined', 'symbol']]
                      + [{'$mod': [2, 1]}] + [{operator: [0, 63]} for operator in operators]):
        queries.extend([{'a': {'$not': condition}}, {'a': {'$elemMatch': condition}},
                        {'a': {'$elemMatch': {'b': condition}}},
                        {'$or': [{'a': condition}, {'_id': 0}]}])
    invalid_conditions = [{'$type': value} for value in [
        None, True, {}, [], [[]], [1, True], '', 'missing', 'ObjectId', 'Integer',
        'null\0', 0, 20, 255, Int64(2**32+1), 1.5, float('nan'), float('inf'),
        Decimal128('1.5'), Decimal128('NaN'), Code('int'), Binary(b'int')]]
    invalid_conditions += [{'$mod': value} for value in [
        None, True, 1, {}, [], [1], [1, 2, 3], [True, 0], [2, True], ['2', 0], [2, '1'],
        [0, 0], [0.9, 0], [Decimal128('0.9'), 0], [float('nan'), 0], [2, float('inf')],
        [float(2**63), 0], [Decimal128('9223372036854775808'), 0],
        [Decimal128('-9223372036854775809'), 0], [2, Decimal128('sNaN')]]]
    invalid_masks = [None, True, {}, '1', -1, 1.5, float('nan'), float('inf'), float(2**63),
                     Decimal128('1.5'), Decimal128('sNaN'), Decimal128('1E+100'),
                     [-1], [1.5], [True], ['1'], [None], [[]], [float('nan')],
                     [Decimal128('1.5')], [Int64(2**31)], [Int64(2**32)]]
    invalid_conditions += [{operator: value} for operator in operators for value in invalid_masks]
    queries += [{'a': condition} for condition in invalid_conditions]
    # These must be parsed even when a preceding branch matches every document.
    queries += [{'$or': [{}, {'a': condition}]} for condition in invalid_conditions]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            database = connection.predicate_compatibility
            collection = database.rows
            collection.insert_many(rows)
            actual = []
            for index, query in enumerate(queries):
                try:
                    result = sorted(row['_id'] for row in collection.find(query, {'_id': 1}).batch_size(7))
                except OperationFailure as error:
                    result = ('error', error.code)
                if expected is not None:
                    assert result == expected[index], (index, query, result, expected[index])
                actual.append(result)
            # Parsing errors must also occur before reading a nonexistent collection.
            for condition in invalid_conditions:
                try:
                    list(database.missing.find({'a': condition}))
                except OperationFailure as error:
                    result = error.code
                else:
                    raise AssertionError(('invalid predicate accepted', condition))
                if expected is not None:
                    assert result == expected[len(actual)], (condition, result, expected[len(actual)])
                actual.append(result)
            for condition in ([{'$type': 'number'}, {'$type': 'array'}, {'$mod': [2.5, 1.5]}]
                              + [{operator: [0, 64]} for operator in operators]):
                projected = list(collection.find({}, {'a': {'$elemMatch': condition}}))
                result = sorted(BSON.encode(row) for row in projected)
                if expected is not None:
                    assert result == expected[len(actual)], (condition, result, expected[len(actual)])
                actual.append(result)
                # Reads and both delete modes must apply the same predicate.
                selected = sorted(row['_id'] for row in collection.find({'a': condition}, {'_id': 1}))
                database.deleted.insert_many(rows)
                removed = database.deleted.delete_one({'a': condition}).deleted_count
                assert removed == bool(selected)
                removed += database.deleted.delete_many({'a': condition}).deleted_count
                assert removed == len(selected)
                assert list(database.deleted.find({'a': condition})) == []
                database.deleted.drop()
            before = sorted(row['_id'] for row in collection.find({}, {'_id': 1}))
            for index, condition in enumerate(invalid_conditions):
                response = database.command({'delete': 'rows', 'deletes': [
                    {'q': {'$or': [{}, {'a': condition}]}, 'limit': 0}]})
                assert response['n'] == 0 and response['writeErrors'], (condition, response)
                assert response['writeErrors'][0]['code'] == actual[len(queries)-len(invalid_conditions)+index][1]
            assert sorted(row['_id'] for row in collection.find({}, {'_id': 1})) == before
            # Large masks stay compact, and high positions do not allocate a
            # bitmap covering every bit up to the requested position.
            size = 2 * 1024 * 1024
            database.large.insert_many([{'_id': 0, 'a': -1}, {'_id': 1, 'a': 0},
                                        {'_id': 2, 'a': Binary(b'\xff'*size)},
                                        {'_id': 3, 'a': Binary(b'')}, {'_id': 4, 'a': '1'}])
            for mask in [Binary(b'\0'*(size-1)+b'\x80'), Binary(b'\xff'*size), [2**31-1]]:
                for operator in operators:
                    result = sorted(row['_id'] for row in drain(database, {
                        'find': 'large', 'filter': {'a': {operator: mask}},
                        'projection': {'_id': 1}, 'batchSize': 0}))
                    if expected is not None:
                        assert result == expected[len(actual)], (operator, result, expected[len(actual)])
                    actual.append(result)
            expected = actual
    return len(expected)
