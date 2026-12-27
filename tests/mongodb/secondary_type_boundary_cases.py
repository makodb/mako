"""Compound seeks at BSON type minima/maxima, including deprecated wire types."""
from itertools import product
import struct

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.datetime_ms import DatetimeMS
from aggregate_cases import compare
from cursor_batch_cases import trace
from predicate_cases import raw_document


def secondary_type_boundaries(addresses, client):
    boundaries = [MinKey(), MaxKey(), None, float('nan'), float('-inf'), float('inf'),
                  '', {}, [], Binary(b''), ObjectId(b'\0' * 12), ObjectId(b'\xff' * 12),
                  False, True, DatetimeMS(-(2**63)), DatetimeMS(2**63 - 1),
                  Timestamp(0, 0), Timestamp(2**32 - 1, 2**32 - 1), Regex(''),
                  Code(''), Code('', scope={})]
    values = boundaries + [0, Int64(1), Decimal128('2'), 'é', {'x': 1}, [1], Binary(b'x'),
                           Timestamp(1, 1), DatetimeMS(0), Regex('x'), Code('x'), Code('x', scope={'a': 1})]
    types = ['number', 'double', 'int', 'long', 'decimal', 'string', 'symbol', 'object',
             'array', 'binData', 'objectId', 'bool', 'date', 'timestamp', 'regex',
             'dbPointer', 'javascript', 'javascriptWithScope', 'undefined', 'null', 'minKey', 'maxKey']
    conditions = [{operator: value} for operator, value in product(['$lt', '$lte', '$gt', '$gte'], boundaries)]
    conditions += [{'$not': {operator: value}} for operator, value in product(['$lt', '$gt'], boundaries)]
    queries = [{'a': condition} for condition in conditions]
    queries += [{'a': {'$type': name}} for name in types]
    queries += [{'$and': [{'a': {'$type': name}}, {'a': {'$exists': True}}]} for name in types]
    queries = [{'$and': [query, {'b': bound}]} for query, bound in product(queries, [2, {'$in': [1, 3]}])]
    total = 0
    for multikey, leading, trailing in product([False, True], [1, -1], [1, -1]):
        documents = [{'_id': i, 'a': [value] if multikey else value, 'b': b}
                     for i, (value, b) in enumerate(product(values, range(5)))]
        # Preserve undefined, symbol and DBPointer without PyMongo's lossy decoding.
        for tag, payload in [(6, b''), (14, struct.pack('<i', 1) + b'\0'),
                             (14, struct.pack('<i', 2) + b'x\0'),
                             (12, struct.pack('<i', 1) + b'\0' * 13),
                             (12, struct.pack('<i', 3) + b'ns\0' + b'\xff' * 12)]:
            for b in range(5):
                value = bytes([tag]) + b'a\0' + payload
                if multikey:
                    value = b'\x04a\0' + raw_document(bytes([tag]) + b'0\0' + payload).raw
                prefix = BSON.encode({'_id': len(documents), 'b': b})[4:-1]
                documents.append(raw_document(prefix + value))
        documents += [{'_id': len(documents) + i, 'b': i} for i in range(5)]
        commands = [{'find': 'rows', 'filter': query, 'hint': 'candidate',
                     'projection': {'_id': 1}, 'batchSize': first}
                    for query, first in product(queries, [0, 1])]
        expected = None
        for address in reversed(addresses):
            with client(address) as connection:
                database = connection.secondary_type_boundaries
                database.rows.insert_many(documents)
                if not multikey:
                    # MongoDB rewrites top-level zero timestamps on insert.
                    # A modifier update preserves zero, establishing identical
                    # stored minima before testing index bounds and seeks.
                    database.rows.update_many({'_id': {'$in': list(range(80, 85))}},
                                              {'$set': {'a': Timestamp(0, 0)}})
                database.rows.create_index([('a', leading), ('b', trailing)], name='candidate')
                actual = [trace(database, command, 3) for command in commands]
                compare(actual, expected, [(multikey, leading, trailing, command) for command in commands])
                expected = actual
                connection.drop_database(database.name)
        total += len(commands)
    print('secondary_type_boundaries', total, 'passed', flush=True)
    return total
