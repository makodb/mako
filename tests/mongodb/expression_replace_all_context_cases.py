"""Replacement across BSON types, lexical scopes, writes and string limits."""
from raw_bson_string_cases import RawDatabase
from bson.raw_bson import RawBSONDocument
from itertools import product
from bson import BSON
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_let_raw_cases import legacy
from expression_sequence_cases import MODES
from expression_replace_all_cases import expression
from group_n_cases import traced


def expression_replace_all_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], range(3), MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_raw); connection.drop_database(db.name); actual = []; previous = None
            for kind, literal, slot, mode in cases:
                value = None if kind == 'undefined' else 'aé😀\0'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                args = ['aé😀\0aé😀\0', 'aé😀\0', 'X']
                args[slot] = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, expression(*args), mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_scopes(addresses, client):
    expressions = []
    for find, replacement in product(['a', 'é', '', '\0'], ['X', '$$arg']):
        expressions += [local({'CURRENT': {'v': '$v'}}, expression('$v', find, replacement)),
            {'$map': {'input': ['$v', 'abc'], 'as': 'x', 'in': expression('$$x', find, replacement)}},
            local({'x': '$$arg'}, [expression('$$x', find, replacement), expression('$$ROOT.v', find, replacement)]),
            {'$reduce': {'input': ['$v', 'abc'], 'initialValue': [], 'in':
                {'$concatArrays': ['$$value', [expression('$$this', find, replacement)]]}}}]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_scopes); connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'aé😀\0aé😀\0'})
            actual = [observe(db, expr, mode, let={'arg': 'abc'}) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_updates(addresses, client):
    expressions = [expression('$v', find, replacement) for find, replacement in
                   product(['a', '', None, 1], ['X', '', None, 1])]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_updates); connection.drop_database(db.name); actual = []
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(['aé😀\0abc', 4, None])])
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


def expression_replace_all_composition(addresses, client):
    cases = list(product(['direct', 'rename', 'computed', 'literal'], ['', 'a', None, 1],
                        ['match', 'project', 'group'], [0, 1, 101])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_composition); connection.drop_database(db.name); actual = []
            for prefix, find, suffix, batch in cases:
                db.rows.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(['abc', 'aé😀\0abc', None, 4])])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed': pipeline = [{'$set': {'v': {'$toUpper': '$v'}}}]
                elif prefix == 'literal': operand = {'$literal': 'aé😀\0abc'}
                expr = expression(operand, find, 'X')
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': None, 'r': {'$push': expr}}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_resources(addresses, client):
    cases = list(product([-1, 0, 1], ['x', 'é'], ['', 'x', 'absent'], ['', 'Y', 'XY', None, 1],
                         ['aggregate', 'group', 'group_key']))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace', socketTimeoutMS=600000) as connection:
            db = RawDatabase(connection.expression_replace_all_resources); connection.drop_database(db.name); actual = []
            for delta, fill, find, replacement, mode in cases:
                size = 16*1024*1024 + delta; chunks, tail = divmod(size, 1024*1024)
                width = len(fill.encode())
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'chunk': fill*(1024*1024//width),
                    'tail': fill*(tail//width) + 'x'*(tail%width)})
                text = {'$concat': ['$chunk']*chunks + ['$tail']}
                actual.append(observe(db, {'$binarySize': expression(text, find, replacement)}, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
