"""Expression comparisons retain BSON type ordering and exact numeric equality."""
from datetime import datetime, timezone
from itertools import product

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from update_cases import outcome

values = [
    None, False, True, 0, 1, -1, Int64(1), Int64(2**53 + 1), float(2**53), 1.0, -0.0,
    float('nan'), float('inf'), float('-inf'), Decimal128('0'), Decimal128('1.00'),
    Decimal128('NaN'), Decimal128('1E-6176'), Decimal128('Infinity'), '', 'x', 'é',
    [], [1], [1, 2], [[1]], {}, {'a': 1}, {'a': Int64(1)}, {'b': 1},
    {'a': 1, 'b': 2}, {'b': 2, 'a': 1}, Binary(b''), Binary(b'a'), Binary(b'a', 2),
    ObjectId('000000000000000000000000'), Regex('x', 'i'), Regex('x', 'm'),
    Code('x'), Code('x', {'a': 1}), Timestamp(0, 0), datetime(1970, 1, 1, tzinfo=timezone.utc),
    MinKey(), MaxKey(),
]
operands = [{'$literal': value} for value in values] + ['$missing', '$$REMOVE', '$a']
operators = ['$eq', '$ne', '$gt', '$gte', '$lt', '$lte', '$cmp']


def find_result(collection, projection):
    try:
        return [row.raw for row in collection.find({}, projection).sort('_id').batch_size(2)]
    except OperationFailure as error:
        return ('command_error', error.code)


def comparison_cases(addresses, client):
    expected = None
    pairs = list(product(operands, repeat=2))
    special = [Binary(b'a', 2), Binary(b'12345'), Code('x\0a'), Code('x\0b'),
               Code('x\0a', {'a': 1}), Code('x\0b', {'a': Int64(1)}),
               {'z': 1}, {'a': 'x'}, {'a': [1]}, {'a': {'x': 1}}]
    pairs.extend(product([{'$literal': value} for value in special], repeat=2))
    arguments = [None, [], [1], [1, 2, 3], {'$unknown': 1}, [{'$unknown': 1}],
                 [{'$slice': [1, 1]}], [1, {'$slice': [1, 1]}],
                 ['$missing', {'$slice': [1, 1]}], [{'$slice': [1, 1]}, '$missing'],
                 [{'$slice': [1, 1]}, {'$slice': [[1], 'bad']}],
                 [{'$slice': [[1], 'bad']}, {'$slice': [1, 1]}]]
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.comparison_compatibility
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            db.rows.insert_one({'_id': 1, 'a': None})
            actual = []
            for left, right in pairs:
                projection = {operator[1:]: {operator: [left, right]} for operator in operators}
                found = find_result(raw, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': projection}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            for operator, argument, populated in product(operators, arguments, [False, True]):
                db.rows.delete_many({})
                if populated:
                    db.rows.insert_one({'_id': 1})
                projection = {'result': {operator: argument}}
                found = find_result(raw, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': projection}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            # Field-based comparisons exercise runtime evaluation in both find
            # and pipelines, rather than only find's constant-folded results.
            db.rows.delete_many({})
            # A zero BSON timestamp is initialized by insert. Use a fixed
            # nonzero timestamp for stored rows; literals still cover zero.
            db.rows.insert_many([{'_id': index, 'a': Timestamp(1, 1) if isinstance(value, Timestamp) else value}
                                 for index, value in enumerate(values)])
            for right in operands:
                projection = {operator[1:]: {operator: ['$a', right]} for operator in operators}
                found = find_result(raw, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': projection}], 'multi': True}]})
                actual.append((found, reply, [row.raw for row in raw.find({}).sort('_id')]))
            if expected is not None:
                differences = [(i, component, repr(a)[:800], repr(b)[:800])
                               for i, (got, wanted) in enumerate(zip(actual, expected))
                               for component, (a, b) in enumerate(zip(got, wanted)) if a != b]
                assert not differences, (len(differences), differences[:10])
            expected = actual
    return 2 * len(actual) + comparison_resource_cases(addresses, client)


def comparison_resource_cases(addresses, client):
    sources = [
        {'_id': 1, 'a': 'x' * (8 * 1024 * 1024)},
        RawBSONDocument(BSON.encode({'_id': 1, 'a': None}).replace(b'\x0aa\0', b'\x06a\0')),
        RawBSONDocument(BSON.encode({'_id': 1, 'a': 'x'}).replace(b'\x02a\0', b'\x0ea\0')),
    ]
    big = ['$a'] * 3
    pairs = [(big, big), (big, ['$a'] * 2), ({'a': big}, {'a': big}),
             ('$a', '$missing'), ('$a', '$$REMOVE'), ('$a', None), ('$a', 'x')]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.comparison_resources
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for source, (left, right) in product(sources, pairs):
                db.rows.delete_many({})
                db.rows.insert_one(source)
                projection = {operator[1:]: {operator: [left, right]} for operator in operators}
                found = find_result(raw, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [
                    {'q': {}, 'u': [{'$replaceWith': {'_id': 1, **projection}}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            # Repeated containers may exceed the final size limit before their
            # comparison reduces the result. Keep reference work bounded while
            # the native test covers the much larger shared representation.
            for shape, depth in [('array', 16), ('object', 16)]:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'a': 1, 'b': Int64(1)})
                wrap = lambda path: [path, path] if shape == 'array' else {'x': path, 'y': path}
                pipeline = [{'$set': {'a': wrap('$a'), 'b': wrap('$b')}}] * depth
                pipeline.append({'$replaceWith': {'_id': 1, 'cmp': {'$cmp': ['$a', '$b']}}})
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': pipeline}]})
                actual.append((reply, [row.raw for row in raw.find({})]))
            if expected is not None:
                differences = [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:8])
            expected = actual
    return len(actual)
