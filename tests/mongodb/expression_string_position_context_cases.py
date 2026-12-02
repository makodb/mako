"""String offsets in raw BSON, scopes, updates, query movement and large values."""
from itertools import product
from bson import BSON
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_let_raw_cases import legacy
from expression_sequence_cases import MODES
from expression_string_position_cases import OPERATORS, expression
from group_n_cases import traced


def expression_string_position_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], OPERATORS, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = connection.expression_string_position_raw; connection.drop_database(db.name)
            actual = []; previous = None
            for kind, literal, op, mode in cases:
                value = None if kind == 'undefined' else 'aé😀\0x'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                operand = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, expression(op, operand), mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_string_position_scopes(addresses, client):
    expressions = []
    for op in OPERATORS:
        expressions += [local({'CURRENT': {'v': '$v'}}, expression(op)),
            {'$map': {'input': ['$v', 'abc'], 'as': 'x', 'in': expression(op, '$$x')}},
            local({'x': '$$arg'}, [expression(op, '$$x'), expression(op, '$$ROOT.v')]),
            {'$reduce': {'input': ['$v', 'abc'], 'initialValue': [], 'in':
                {'$concatArrays': ['$$value', [expression(op, '$$this')]]}}}]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_string_position_scopes; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'aé😀x'})
            actual = [observe(db, expr, mode, let={'arg': 'abcabc'}) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_string_position_updates(addresses, client):
    expressions = [expression(op) for op in OPERATORS] + [
        {'$substrBytes': ['$v', 2, 1]}, {'$substrCP': ['$v', 1, 2]},
        {'$strLenBytes': '$missing'}, {'$indexOfCP': ['$v', '', 0, 0]}]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_string_position_updates; connection.drop_database(db.name)
            actual = []
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(['aé😀x', 4, None])])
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


def expression_string_position_composition(addresses, client):
    cases = list(product(['direct', 'rename', 'computed', 'literal'], OPERATORS,
                        ['match', 'project', 'group'], [0, 1, 101])); expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_string_position_composition; connection.drop_database(db.name)
            actual = []
            for prefix, op, suffix, batch in cases:
                db.rows.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(['abc', 'aé😀x', None, 4])])
                pipeline = []; operand = '$v'
                if prefix == 'rename': pipeline = [{'$project': {'w': '$v'}}]; operand = '$w'
                elif prefix == 'computed': pipeline = [{'$set': {'v': {'$toUpper': '$v'}}}]
                elif prefix == 'literal': operand = {'$literal': 'aé😀x'}
                expr = expression(op, operand)
                if suffix == 'match': pipeline += [{'$match': {'$expr': expr}}, {'$project': {'_id': 1}}]
                elif suffix == 'project': pipeline += [{'$project': {'_id': 1, 'r': expr}}]
                else: pipeline += [{'$group': {'_id': None, 'r': {'$push': expr}}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_string_position_resources(addresses, client):
    cases = list(product([-1, 0, 1], OPERATORS, ['aggregate', 'group', 'group_key'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_string_position_resources; connection.drop_database(db.name)
            actual = []
            for delta, op, mode, consume in cases:
                size = 16*1024*1024 + delta; chunks, tail = divmod(size, 1024*1024)
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'chunk': 'é'*(512*1024), 'tail': 'x'*tail})
                text = {'$concat': ['$chunk']*chunks + ['$tail']}
                expr = expression(op, text)
                if consume: expr = {'$eq': [expr, 0]}
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
