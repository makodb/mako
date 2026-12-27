"""Array access, size and membership preserve BSON values and error ordering."""
from itertools import product

from bson import BSON, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from comparison_cases import values
from type_expression_cases import find_rows, raw_row
from update_cases import outcome


def literal(value):
    return {'$literal': value}


def check(actual, expected, cases=None):
    if expected is None:
        return
    differences = [(index, repr(cases[index])[:500] if cases is not None else '',
                    repr(got)[:1200], repr(wanted)[:1200])
                   for index, (got, wanted) in enumerate(zip(actual, expected)) if got != wanted]
    assert len(actual) == len(expected)
    assert not differences, (len(differences), differences[:10])


def evaluate(db, raw, expression):
    found = find_rows(raw, {}, {'r': expression})
    filtered = find_rows(raw, {'$expr': expression}, {'_id': 1})
    reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expression}}], 'multi': True}]})
    return found, filtered, reply, [row.raw for row in raw.find({}).sort('_id')]


def array_expression_cases(addresses, client):
    operands = [literal(value) for value in values] + ['$missing', '$$REMOVE', '$a', '$a.x']
    indices = [None, False, True, '1', [], {}, 0, 1, -1, -4, 3, 1.0, -0.0, 1.5,
               Int64(1), Decimal128('1.00'), Decimal128('1.1'), Decimal128('1E-6176'),
               Decimal128('NaN'), Decimal128('Infinity'), float('nan'), float('inf'),
               2**31-1, 2**31, Int64(2**63-1), -2**31, -2**31-1]
    indices = [literal(value) for value in indices] + ['$b', '$missing', '$$REMOVE']
    cases = [{'$arrayElemAt': [array, index]} for array, index in product(operands, indices)]
    cases += [{operator: [operand]} for operator, operand in product(['$first', '$last', '$size'], operands)]
    haystacks = [literal(value) for value in [
        [], [None], [1], [Int64(2**53 + 1)], [float(2**53)], [Regex('x')], ['x'], [[1]],
        [{'a': 1}], [float('nan'), Decimal128('NaN')], [MinKey(), MaxKey()], None,
    ]] + ['$missing', '$a', ['$missing'], ['$a'], ['$$REMOVE']]
    cases += [{'$in': [needle, haystack]} for needle, haystack in product(operands, haystacks)]
    for value in values:
        cases.extend([{'$arrayElemAt': [literal([value]), 0]},
                      {'$first': literal([value])}, {'$last': literal([value])}])
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.array_expression_compatibility
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for expression in cases:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'a': [1, Int64(2), None, {'x': [3]}], 'b': 1, 'r': 'old'})
                actual.append(evaluate(db, raw, expression))
            check(actual, expected, cases)
            expected = actual
    return (3 * len(actual) + array_expression_runtime(addresses, client)
            + array_expression_errors(addresses, client)
            + array_expression_execution(addresses, client)
            + array_expression_resources(addresses, client))


def array_expression_runtime(addresses, client):
    cases = [{'$arrayElemAt': ['$a', index]} for index in [0, -1, -3, 3, '$b', '$missing']]
    cases += [{operator: '$a'} for operator in ['$first', '$last', '$size']]
    cases += [{'$in': [needle, haystack]} for needle, haystack in product(
        ['$a', '$missing', None, 1, Regex('x')], ['$a', ['$a'], ['$missing'], [None]],
    )]
    sources = [None, {'_id': 1}]
    for value in values:
        value = Timestamp(1, 1) if isinstance(value, Timestamp) else value
        sources += [{'_id': 1, 'a': value, 'b': 1}, {'_id': 1, 'a': [value], 'b': 0}]
    sources += [raw_row(b'\x06a\0'), raw_row(b'\x0ea\0\x02\0\0\0x\0'),
                raw_row(b'\x0ca\0\x03\0\0\0ns\0' + ObjectId('000000000000000000000001').binary)]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.array_expression_runtime
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for source, expression in product(sources, cases):
                db.rows.delete_many({})
                if source is not None:
                    db.rows.insert_one(source)
                actual.append(evaluate(db, raw, expression))
            check(actual, expected)
            expected = actual
    return 3 * len(actual)


def array_expression_errors(addresses, client):
    arguments = [None, [], [1], [1, 2, 3], {'$unknown': 1}, [1, {'$unknown': 1}],
                 [{'$unknown': 1}, {'$slice': [1, 1]}],
                 [{'$slice': [1, 1]}, {'$slice': [[1], 'bad']}],
                 [{'$slice': [[1], 'bad']}, {'$slice': [1, 1]}],
                 [None, {'$slice': [1, 1]}], [{'$slice': [1, 1]}, None],
                 {'$slice': ['$a', 1]}, '$$', '$a..b', '$$unknown',
                 {'$cond': [False, {'$slice': [1, 1]}, '$missing']}]
    cases = [{operator: argument} for operator, argument in product(
        ['$arrayElemAt', '$first', '$last', '$size', '$in'], arguments,
    )]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.array_expression_errors
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for populated, expression in product([False, True], cases):
                db.rows.delete_many({})
                if populated:
                    db.rows.insert_one({'_id': 1, 'a': 1})
                actual.append(evaluate(db, raw, expression))
            check(actual, expected)
            expected = actual
    return 3 * len(actual)


def array_expression_execution(addresses, client):
    expressions = [{'$arrayElemAt': ['$a', '$b']}, {'$first': '$a'}, {'$last': '$a'},
                   {'$size': '$a'}, {'$in': [1, '$a']}]
    sources = [[{'_id': 1, 'a': [1, 2], 'b': 0}, {'_id': 2, 'a': 1, 'b': 0}, {'_id': 3, 'a': [3], 'b': 0}],
               [{'_id': 1, 'a': [], 'b': -1}, {'_id': 2, 'a': None, 'b': 0}, {'_id': 3, 'a': [3], 'b': 0}]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.array_expression_execution
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for source, expression, ordered in product(sources, expressions, [True, False]):
                db.rows.delete_many({})
                db.rows.insert_many(source)
                reply = outcome(db, {'update': 'rows', 'ordered': ordered, 'updates': [
                    {'q': {}, 'u': [{'$set': {'r': expression}}], 'multi': True},
                    {'q': {}, 'u': {'$set': {'after': True}}, 'multi': True},
                ]})
                actual.append((reply, [row.raw for row in raw.find({}).sort('_id')]))
                # Keep already-returned batches when a later row's expression fails.
                cursor, rows = None, []
                try:
                    cursor = db.command({'find': 'rows', 'projection': {'r': expression},
                                         'sort': {'_id': 1}, 'batchSize': 1})['cursor']
                    rows.extend(BSON.encode(row) for row in cursor['firstBatch'])
                    while cursor['id']:
                        cursor = db.command({'getMore': cursor['id'], 'collection': 'rows', 'batchSize': 1})['cursor']
                        rows.extend(BSON.encode(row) for row in cursor['nextBatch'])
                except OperationFailure as error:
                    rows.append(('command_error', error.code))
                    if cursor and cursor['id']:
                        try:
                            db.command({'getMore': cursor['id'], 'collection': 'rows'})
                        except OperationFailure as closed:
                            rows.append(('closed', closed.code))
                        else:
                            raise AssertionError('array expression failure left a live cursor')
                actual.append(rows)
            check(actual, expected)
            expected = actual
    return len(actual)


def array_expression_resources(addresses, client):
    big = ['$a'] * 3
    cases = [{'$arrayElemAt': [big, 0]}, {'$first': [big]}, {'$last': [big]},
             {'$size': [big]}, {'$in': ['$a', big]},
             {'$size': [{'$arrayElemAt': [[big], 0]}]},
             {'$in': [big, [big]]}, {'$in': [big, ['$a']]},
             {'$arrayElemAt': [[big], 0]}, {'$first': [[big]]}, {'$last': [[big]]},
             {'$size': {'a': big}}, {'$arrayElemAt': [{'a': big}, 0]}]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.array_expression_resources
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for expression in cases:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'a': 'x' * (8 * 1024 * 1024)})
                found = find_rows(raw, {}, {'r': expression})
                reply = outcome(db, {'update': 'rows', 'updates': [
                    {'q': {}, 'u': [{'$replaceWith': {'_id': 1, 'r': expression}}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            # A large selected element can be consumed by a later pipeline stage.
            db.rows.delete_many({})
            db.rows.insert_one({'_id': 1, 'a': 'x' * (8 * 1024 * 1024)})
            reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [
                {'$set': {'r': {'$arrayElemAt': [[big], 0]}}},
                {'$replaceWith': {'_id': 1, 'size': {'$size': '$r'}}},
            ]}]})
            actual.append((reply, [row.raw for row in raw.find({})]))
            check(actual, expected)
            expected = actual
    return len(actual)
