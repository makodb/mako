"""Regex scopes, writes, cursor lifetimes and output allocation limits."""
from itertools import product
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_let_raw_cases import legacy
from expression_sequence_cases import MODES
from expression_regex_cases import ABSENT, OPERATORS, expression
from raw_bson_string_cases import RawDatabase


def expression_regex_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], [False, True], range(3), [False, True], OPERATORS, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_regex_raw); connection.drop_database(db.name)
            actual = []; previous = None
            for kind, literal, slot, explicit_options, op, mode in cases:
                value = None if kind == 'undefined' else 'a'
                if kind != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                    previous = kind
                args = ['aba', 'a', '' if explicit_options else ABSENT]
                args[slot] = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, expression(op, *args), mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_regex_scopes(addresses, client):
    expressions = []
    for op, pattern, options in product(OPERATORS, ['a', '$$pattern'], [ABSENT, '', '$$options', None]):
        expressions += [local({'CURRENT': {'v': '$v'}}, expression(op, '$v', pattern, options)),
            {'$map': {'input': ['$v', 'abc'], 'as': 'x', 'in': expression(op, '$$x', pattern, options)}},
            local({'text': '$$arg'}, [expression(op, '$$text', pattern, options),
                                    expression(op, '$$ROOT.v', pattern, options)]),
            {'$reduce': {'input': ['$v', 'abc'], 'initialValue': [], 'in':
                {'$concatArrays': ['$$value', [expression(op, '$$this', pattern, options)]]}}}]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_regex_scopes); connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 'aé😀\0Abca'})
            actual = [observe(db, expr, mode, let={'arg': 'abc', 'pattern': '(a)(b)?', 'options': 'i'})
                      for expr, mode in cases]
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_regex_updates(addresses, client):
    expressions = [expression(op, '$v', pattern, options) for op, pattern, options in
                   product(OPERATORS, ['a', '', '(', None, 1], [ABSENT, '', 'i', None, 1])]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_regex_updates); connection.drop_database(db.name); actual = []
            def write(command):
                try:
                    reply = db.command(command)
                    return {'n': reply['n'], 'nModified': reply['nModified'],
                            'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])],
                            'upserted': [row.raw.hex() for row in reply.get('upserted', [])]}
                except OperationFailure as error:
                    return {'command_error': error.code, 'name': error.details.get('codeName')}
            for expr, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': v} for i, v in enumerate(['aé😀\0abc', 4, None])])
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'partial': True}},
                    {'$set': {'r': expr}}], 'multi': multi}]}
                result = write(command)
                command['update'] = 'missing'; command['updates'][0].update(q={'_id': 99}, upsert=upsert)
                missing = write(command)
                actual.append((result, missing, [row.raw.hex() for row in db.rows.find({}).sort('_id')],
                               [row.raw.hex() for row in db.missing.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


RESOURCE_PARTS = 6


def expression_regex_resources(addresses, client, *, part=None):
    cases = list(product([100000, 250000, 500000, 750000], ['', '.', '(.)', '(.)(.)?', '(.)|(x)'],
                         ['aggregate', 'group', 'group_key']))
    if part is not None:
        # Each case replaces the input. Distribute large and small subjects
        # across workers and compare the same slice on both engines.
        cases = cases[part::RESOURCE_PARTS]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_regex_resources; connection.drop_database(db.name); actual = []
            for size, pattern, mode in cases:
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'a'*size})
                # Inspection consumes the computed array without serializing a
                # giant response, exposing the expression's allocation limit.
                expr = {'$isArray': expression('$regexFindAll', '$v', pattern)}
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_regex_capture_limits(addresses, client):
    # Long lookahead captures reach the allocation boundary with a small
    # subject. Check both sides of each engine's expected per-result budget.
    cases = []
    for width, overhead, offset, mode in product([4096, 8192], [469, 162], [-1, 0, 1],
                                                ['aggregate', 'group', 'group_key']):
        matches = (125*1024*1024)//(width+overhead) + offset
        cases.append((width, matches+width-1, mode))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_regex_capture_limits; connection.drop_database(db.name); actual = []
            for width, size, mode in cases:
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'a'*size})
                expr = {'$isArray': expression('$regexFindAll', '$v', f'(?=(a{{{width}}}))')}
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
