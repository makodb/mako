"""Trim byte caps, raw BSON, lexical scopes, mutations and intermediate strings."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_let_raw_cases import legacy
from expression_sequence_cases import MODES
from expression_trim_cases import OPERATORS, expression, MISSING
from group_n_cases import traced


def expression_trim_limits(addresses, client):
    cases = list(product([4095, 4096, 4097], [1, 2, 3, 4], ['', None, 1, ' xé你😀 '],
                         OPERATORS, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_trim_limits; connection.drop_database(db.name); actual = []
            for size, width, value, op, literal, mode in cases:
                char = ['x', 'é', '你', '😀'][width-1]
                chars = char*(size//width) + 'x'*(size%width)
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': value, 'chars': chars})
                actual.append(observe(db, expression(op, '$v', {'$literal': chars} if literal else '$chars'), mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], OPERATORS, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_trim_raw; connection.drop_database(db.name); actual = []; previous = None
            for kind, literal, op, chars, mode in cases:
                value = None if kind == 'undefined' else ' aé😀\0'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                operand = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                expr = expression(op, ' aé😀x aé😀 ', operand) if chars else expression(op, operand)
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_scopes(addresses, client):
    expressions = []
    for op, chars in product(OPERATORS, [MISSING, ' aé😀']):
        expressions += [local({'CURRENT': {'v': '$v'}}, expression(op, chars=chars)),
            {'$map': {'input': ['$v', ' abc '], 'as': 'x', 'in': expression(op, '$$x', chars)}},
            local({'x': '$$arg'}, [expression(op, '$$x', chars), expression(op, '$$ROOT.v', chars)]),
            {'$reduce': {'input': ['$v', ' abc '], 'initialValue': [], 'in':
                {'$concatArrays': ['$$value', [expression(op, '$$this', chars)]]}}}]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_trim_scopes; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': ' aé😀x aé😀 '})
            actual = [observe(db, expr, mode, let={'arg': ' abc '}) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_updates(addresses, client):
    expressions = [expression(op, '$v', chars) for op, chars in
                   product(OPERATORS, [MISSING, ' aé😀', None, 1, 'x'*4097])]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_trim_updates; connection.drop_database(db.name); actual = []
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate([' aé😀x aé😀 ', 4, None])])
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]}
                reply = db.command(command)
                result = {'n': reply['n'], 'nModified': reply['nModified'],
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                command['update'] = 'missing'; command['updates'][0].update(q={'_id': 99}, upsert=upsert)
                reply = db.command(command)
                result['missing'] = {'n': reply['n'], 'nModified': reply['nModified'],
                    'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])],
                    'upserted': reply.get('upserted', [])}
                actual.append((result, [BSON.encode(r).hex() for r in db.rows.find({}).sort('_id')],
                               [BSON.encode(r).hex() for r in db.missing.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_composition(addresses, client):
    cases = list(product(['direct', 'rename', 'computed', 'literal'], OPERATORS,
                        ['match', 'project', 'group'], [0, 1, 101])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_trim_composition; connection.drop_database(db.name); actual = []
            for prefix, op, suffix, batch in cases:
                db.rows.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate([' abc ', ' aé😀x ', None, 4])])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed': pipeline = [{'$set': {'v': {'$toUpper': '$v'}}}]
                elif prefix == 'literal': operand = {'$literal': ' aé😀x '}
                expr = expression(op, operand)
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': None, 'r': {'$push': expr}}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_resources(addresses, client):
    cases = list(product([-1, 0, 1], ['x', ' '], OPERATORS, ['aggregate', 'group', 'group_key'],
                         [MISSING, 'x', None, 'x'*4097]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_trim_resources; connection.drop_database(db.name); actual = []
            for delta, fill, op, mode, chars in cases:
                size = 16*1024*1024 + delta; chunks, tail = divmod(size, 1024*1024)
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'chunk': fill*(1024*1024), 'tail': fill*tail})
                text = {'$concat': ['$chunk']*chunks + ['$tail']}
                actual.append(observe(db, {'$binarySize': expression(op, text, chars)}, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
