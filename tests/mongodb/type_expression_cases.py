"""Type expressions preserve all BSON types, missing values and evaluation order."""
from itertools import product
import struct

from bson import BSON, ObjectId
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from comparison_cases import values
from update_cases import outcome


def raw_row(element):
    body = b'\x10_id\0' + struct.pack('<i', 1) + element + b'\0'
    return RawBSONDocument(struct.pack('<i', len(body) + 4) + body)


def find_rows(raw, query, projection):
    try:
        return [row.raw for row in raw.find(query, projection).sort('_id').batch_size(2)]
    except OperationFailure as error:
        return ('command_error', error.code)


def type_expression_cases(addresses, client):
    operators = ['$type', '$isNumber', '$isArray']
    operands = [{'$literal': value} for value in values]
    operands += ['$a', '$a.x', '$a.0', '$missing', '$$ROOT', '$$REMOVE',
                 ['$missing'], {'x': '$missing'}, {'$slice': ['$a', 1]},
                 {'$cond': [{'$isArray': '$a'}, '$a', '$$REMOVE']}]
    rows = [{'_id': 1}, {'_id': 1, 'a': 1}, {'_id': 1, 'a': [1, {'x': 2}]},
            {'_id': 1, 'a': {'x': [1]}}]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.type_expression_compatibility
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for row, operand, wrapped in product(rows, operands, [False, True]):
                db.rows.delete_many({})
                db.rows.insert_one(row)
                # Each operator receives exactly one expression, including arrays.
                argument = [operand] if wrapped or isinstance(operand, list) else operand
                projection = {operator[1:]: {operator: argument} for operator in operators}
                found = find_rows(raw, {}, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': projection}]}]})
                filters = [find_rows(raw, {'$expr': {'$eq': [projection[operator[1:]], target]}}, {'_id': 1})
                           for operator, target in zip(operators, ['missing', True, True])]
                actual.append((found, reply, [row.raw for row in raw.find({})], filters))
            # Deprecated wire types must retain their expression type names.
            sources = [raw_row(b'\x06a\0'), raw_row(b'\x0ea\0\x02\0\0\0x\0'),
                       raw_row(b'\x0ca\0\x03\0\0\0ns\0' + ObjectId('000000000000000000000001').binary)]
            for source in sources:
                db.rows.delete_many({})
                db.rows.insert_one(source)
                projection = {operator[1:]: {operator: '$a'} for operator in operators}
                found = find_rows(raw, {}, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$replaceWith': projection}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            if expected is not None:
                differences = [(i, a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:8])
            expected = actual
    return len(actual) + type_expression_errors(addresses, client, operators) + type_expression_resources(addresses, client, operators)


def type_expression_errors(addresses, client, operators):
    arguments = [[], [1, 2], [1, {'$unknown': 1}], [{'$unknown': 1}, 2],
                 [{'$slice': [1, 1]}, 2], {'$unknown': 1}, {'$slice': [1, 1]},
                 ['$a', '$missing'], [['$a', {'$slice': [1, 1]}]],
                 {'x': {'$slice': ['$a', 1]}},
                 {'$cond': [False, {'$slice': [1, 1]}, '$missing']},
                 {'$switch': {'branches': [{'case': False, 'then': '$a'}]}},
                 '$$unknown', '$', '$a..b', {'$eq': [1, 1]}]
    cases = list(product([False, True], operators, arguments))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.type_expression_errors
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for populated, operator, argument in cases:
                db.rows.delete_many({})
                if populated:
                    db.rows.insert_one({'_id': 1, 'a': 1})
                expression = {operator: argument}
                found = find_rows(raw, {}, {'r': expression})
                filtered = find_rows(raw, {'$expr': expression}, {'_id': 1})
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expression}}]}]})
                actual.append((found, filtered, reply, [row.raw for row in raw.find({})]))
            if expected is not None:
                differences = [(i, cases[i], a, b) for i, (a, b) in enumerate(zip(actual, expected)) if a != b]
                assert not differences, (len(differences), differences[:8])
            expected = actual
    return len(actual)


def type_expression_resources(addresses, client, operators):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=60000) as connection:
            db = connection.type_expression_resources
            raw = db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument))
            actual = []
            for operand in [['$a'] * 3, {'a': ['$a'] * 3}]:
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 1, 'a': 'x' * (8 * 1024 * 1024)})
                projection = {operator[1:]: {operator: [operand]} for operator in operators}
                found = find_rows(raw, {}, projection)
                reply = outcome(db, {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$replaceWith': projection}]}]})
                actual.append((found, reply, [row.raw for row in raw.find({})]))
            if expected is not None:
                assert actual == expected
            expected = actual
    return len(actual)
