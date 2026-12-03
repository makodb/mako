"""Typed conversions through BSON fixtures, lexical scopes, lazy fallbacks and writes."""
from itertools import product
from pathlib import Path
from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from bson.codec_options import DatetimeConversion
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_let_cases import local
from expression_sequence_cases import MODES
from expression_unary_cases import PARSER_OPERANDS
from raw_bson_string_cases import RawDatabase

OPERATORS = ['$toBool', '$toInt', '$toLong', '$toDouble', '$toDecimal', '$toString',
             '$toDate', '$toObjectId', '$toUUID']


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace',
                    datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = RawDatabase(connection[name]); connection.drop_database(db.name)
            db.create_collection('empty'); actual = []; previous = None
            for value, expr, mode, collection, batch in cases:
                row = value.raw if isinstance(value, RawBSONDocument) else BSON.encode(
                    {'_id': 0, 'v': value, 'zero': 0, 'flag': True})
                if row != previous:
                    db.rows.delete_many({}); db.command({'insert': 'rows', 'documents': [RawBSONDocument(row)],
                        'bypassEmptyTsReplacement': True}); previous = row
                actual.append(observe(db, expr, mode, collection, batch))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_cast_fixtures(addresses, client):
    path = Path(__file__).resolve().parents[2] / 'crates/mako-mongodb/tests/fixtures/expression_cast.tsv'
    cases = []
    for line in path.read_text().splitlines():
        if line.startswith('#'): continue
        root, expression, mode, _ = line.split('\t')
        cases.append((RawBSONDocument(bytes.fromhex(root)), RawBSONDocument(bytes.fromhex(expression))['r'],
                      mode, 'rows', 101))
    return run(addresses, client, 'expression_cast_fixtures', cases)


def expression_cast_parser(addresses, client):
    expressions = [{op: operand} for op, operand in product(OPERATORS, PARSER_OPERANDS)]
    expressions += [{'$convert': operand} for operand in PARSER_OPERANDS]
    fields = {'input': '$v', 'to': 'int', 'format': 'auto', 'onError': 'ERROR', 'onNull': 'NULL'}
    expressions += [{'$convert': {key: value for key, value in fields.items() if key != missing}}
                    for missing in fields]
    for name, value in product(list(fields)+['unknown'], [None, '$v', '$$UNKNOWN', {'$bad': 1}, {'$size': 1}]):
        expressions.append({'$convert': fields | {name: value}})
    return run(addresses, client, 'expression_cast_parser',
        [(4, expr, mode, collection, batch) for expr, mode, collection, batch in
         product(expressions, ['aggregate', 'projection', 'query', 'group'], ['rows', 'empty'], [0, 101])])


def expression_cast_optimization(addresses, client):
    expressions = []
    for target, operand, fallback in product(['int', 'string', 'date', 'bool'], ['$v', None, '$$REMOVE'], [False, True]):
        fields = {'input': operand, 'to': target}
        if fallback: fields.update(onError={'$add': [1, '$zero']}, onNull='$$REMOVE')
        base = {'$convert': fields}; divide = {'$divide': [1, '$zero']}
        expressions += [base, {'$cond': [True, 7, base]}, {'$cond': [False, base, 7]},
            {'$and': [False, base]}, {'$or': [True, base]}, {'$ifNull': [base, 'NULL']},
            {'$add': [base, divide]}, {'$subtract': [base, divide]}, {'$round': [base, divide]},
            {'$concat': [base, divide]}, {'$regexFind': {'input': 'a', 'regex': base, 'options': divide}}]
    return run(addresses, client, 'expression_cast_optimization',
        [(value, expr, mode, collection, batch) for value, expr, mode, collection, batch in
         product(['4', 'bad', None], expressions, MODES, ['rows', 'empty'], [0, 101])])


def expression_cast_scopes(addresses, client):
    expressions = []
    for target, fallback in product(['int', 'string', '$$target'], [False, True]):
        def convert(value):
            fields = {'input': value, 'to': target}
            if fallback: fields.update(onError='$$error', onNull='$$null')
            return {'$convert': fields}
        expressions += [local({'CURRENT': {'v': '$v'}}, convert('$v')),
            {'$map': {'input': ['$v', 'bad', None], 'as': 'x', 'in': convert('$$x')}},
            local({'x': '$$arg'}, [convert('$$x'), convert('$$ROOT.v')]),
            {'$reduce': {'input': ['$v', 'bad', None], 'initialValue': [],
                'in': {'$concatArrays': ['$$value', [convert('$$this')]]}}}]
    cases = list(product(expressions, MODES)); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = RawDatabase(connection.expression_cast_scopes); connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': '4'})
            actual = [observe(db, expr, mode, let={'arg': '42', 'target': 'long', 'error': 'ERROR', 'null': 'NULL'})
                      for expr, mode in cases]
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_cast_updates(addresses, client):
    expressions = [{op: '$v'} for op in OPERATORS]
    expressions += [{'$convert': {'input': '$v', 'to': target, 'onError': '$$REMOVE', 'onNull': '$$REMOVE'}}
                    for target in ['int', 'date', 'decimal', 'objectId', 'bool']]
    cases = list(product(expressions, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = RawDatabase(connection.expression_cast_updates); connection.drop_database(db.name); actual = []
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
                db.rows.insert_many([{'_id': i, 'v': value, 'r': 'old'} for i, value in enumerate(['4', 'bad', None])])
                command = {'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'partial': True}},
                    {'$set': {'r': expr}}], 'multi': multi}]}
                result = write(command)
                command['update'] = 'missing'; command['updates'][0].update(q={'_id': 99}, upsert=upsert)
                missing = write(command)
                actual.append((result, missing, [row.raw.hex() for row in db.rows.find({}).sort('_id')],
                               [row.raw.hex() for row in db.missing.find({})]))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
