"""Conversion allocation limits and error BSON limits at their distinct phases."""
import hashlib
from itertools import product
from bson import Binary
from pymongo.errors import OperationFailure
from aggregate_cases import compare


def observe(database, expression, mode, batch=101):
    measured = {'$binarySize': expression}
    stage = ({'$project': {'r': measured}} if mode == 'aggregate' else
             {'$group': {'_id': None, 'r': {'$first': measured}}})
    try:
        reply = database.command({'aggregate': 'rows', 'pipeline': [stage], 'cursor': {'batchSize': batch}})
        rows = reply['cursor']['firstBatch']
        while reply['cursor']['id']:
            reply = database.command({'getMore': reply['cursor']['id'], 'collection': 'rows'})
            rows += reply['cursor']['nextBatch']
        return {'rows': rows}
    except OperationFailure as error:
        message = error.details['errmsg'].encode()
        return {'code': error.code, 'codeName': error.details.get('codeName'),
                'message_bytes': len(message), 'message_sha256': hashlib.sha256(message).hexdigest()}


def expression_cast_resources(addresses, client):
    # Hex output reaches the string limit with an 8 MiB input. Base64 reaches
    # it near 12 MiB. Diagnostic BSON reaches its limit at a different size.
    allocations = [('hex', n, 'valid') for n in [8388607, 8388608, 8388609]]
    allocations += [(fmt, n, 'valid') for fmt, n in
                    product(['base64', 'base64url', 'auto'], [12582909, 12582910, 12582911, 12582912])]
    diagnostics = [('hex', n, 'valid') for n in [8396667, 8396668]]
    diagnostics += [('uuid', n, 'valid') for n in [0, 16, 8396677, 8396678]]
    diagnostics += [('utf8', n, 'invalid') for n in [16, 8396673, 8396674]]
    cases = [(fmt, size, content, literal, fallback, mode)
             for fmt, size, content in allocations + diagnostics
             for literal, fallback, mode in product([False, True], [False, True], ['aggregate', 'group'])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_cast_resources; connection.drop_database(db.name)
            actual = []; previous = None
            for fmt, size, content, literal, fallback, mode in cases:
                if previous != (size, content):
                    binary = Binary((b'\xff' if content == 'invalid' else b'a') * size)
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': binary})
                    previous = size, content
                args = {'input': {'$literal': binary} if literal else '$v', 'to': 'string', 'format': fmt}
                if fallback: args['onError'] = 'caught'
                actual.append(observe(db, {'$convert': args}, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_cast_input_resources(addresses, client):
    cases = list(product([16777215, 16777216], ['base64', 'hex', 'utf8'],
                         [False, True], ['aggregate', 'group']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_cast_input_resources; connection.drop_database(db.name)
            actual = []; previous = None
            for size, fmt, fallback, mode in cases:
                if previous != size:
                    db.rows.delete_many({})
                    db.rows.insert_one({'_id': 0, 'v': 'a' * (size // 2 - 16), 'tail': 'a' * (size % 2 + 32)})
                    previous = size
                binary = {'$convert': {'input': {'$concat': ['$v', '$v', '$tail']},
                                      'to': 'binData', 'format': 'utf8'}}
                args = {'input': binary, 'to': 'string', 'format': fmt}
                if fallback: args['onError'] = 'caught'
                result = observe(db, {'$convert': args}, mode)
                # The input concat error message is audited separately.
                if result.get('code') == 16493:
                    result = {'code': result['code'], 'codeName': result['codeName']}
                actual.append(result)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_cast_cursor_resources(addresses, client):
    operands = [('hex', n, 'valid') for n in [8396671, 8396672]]
    operands += [('uuid', n, 'valid') for n in [0, 8396681, 8396682]]
    operands += [('utf8', n, 'invalid') for n in [8396677, 8396678]]
    cases = [(fmt, size, content, fallback, mode) for fmt, size, content in operands
             for fallback, mode in product([False, True], ['aggregate', 'group'])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_cast_cursor_resources; connection.drop_database(db.name)
            actual = []; previous = None
            for fmt, size, content, fallback, mode in cases:
                if previous != (size, content):
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0,
                        'v': Binary((b'\xff' if content == 'invalid' else b'a') * size)})
                    previous = size, content
                args = {'input': '$v', 'to': 'string', 'format': fmt}
                if fallback: args['onError'] = 'caught'
                actual.append(observe(db, {'$convert': args}, mode, batch=0))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
