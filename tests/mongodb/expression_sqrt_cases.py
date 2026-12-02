"""Square roots across BSON numeric widths, decimal cohorts and executor phases."""
from itertools import product
import random
import struct
from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from bson.codec_options import DatetimeConversion
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_unary_cases import VALUES, PARSER_OPERANDS
from raw_bson_string_cases import RawDatabase


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument,
                    datetime_conversion=DatetimeConversion.DATETIME_AUTO) as connection:
            db = RawDatabase(connection[name]); connection.drop_database(db.name)
            db.create_collection('empty'); actual = []; previous = None
            for value, expr, mode, collection, batch in cases:
                row = BSON.encode({'_id': 0, 'v': value, 'zero': 0, 'flag': True})
                if row != previous:
                    db.rows.delete_many({}); db.command({'insert': 'rows',
                        'documents': [RawBSONDocument(row)], 'bypassEmptyTsReplacement': True}); previous = row
                actual.append(observe(db, expr, mode, collection, batch))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_sqrt_parser(addresses, client):
    return run(addresses, client, 'expression_sqrt_parser',
        [(4, {'$sqrt': operand}, mode, collection, batch) for operand, mode, collection, batch
         in product(PARSER_OPERANDS, MODES, ['rows', 'empty', 'missing'], [0, 101])])


def expression_sqrt_values(addresses, client):
    return run(addresses, client, 'expression_sqrt_values',
        [(value, {'$sqrt': {'$literal': value} if literal else '$v'}, mode, 'rows', 101)
         for value, literal, mode in product(VALUES, [False, True], MODES)])


def precision_values():
    rng = random.Random(0x8_5A47); values = []
    exponents = [-6176, -6175, -100, -3, -2, -1, 0, 1, 2, 3, 100, 6110, 6111]
    coefficients = [0, 1, 2, 3, 4, 9, 10, 16, 25, 100, 10**33-1, 10**33, 10**34-1]
    for coefficient, exponent in product(coefficients, exponents):
        bits = ((exponent+6176) << 113) | coefficient
        values += [Decimal128.from_bid((bits | (sign << 127)).to_bytes(16, 'little')) for sign in [0, 1]]
    for _ in range(400):
        root = rng.randrange(1, 10**17)
        for coefficient in [root*root-1, root*root, root*root+1]:
            exponent = rng.choice(exponents)
            values.append(Decimal128.from_bid((((exponent+6176) << 113) | coefficient).to_bytes(16, 'little')))
    for _ in range(400):
        coefficient = rng.randrange(10**34); exponent = rng.randrange(-6176, 6112)
        values.append(Decimal128.from_bid((((exponent+6176) << 113) | coefficient).to_bytes(16, 'little')))
        values.append(struct.unpack('<d', rng.getrandbits(64).to_bytes(8, 'little'))[0])
    values += [Int64(value) for power in range(2, 63) for value in [2**power-1, 2**power, -2**power]]
    return values


def expression_sqrt_precision(addresses, client):
    return run(addresses, client, 'expression_sqrt_precision',
        [(value, {'$sqrt': '$v'}, mode, 'rows', 101)
         for value, mode in product(precision_values(), ['aggregate', 'group', 'group_key'])])


def expression_sqrt_optimization(addresses, client):
    expressions = []
    for operand in ['$v', None, 1, -1, '$$REMOVE', {'$add': [None, '$zero']},
                    {'$divide': [1, '$zero']}, {'$trim': {'input': None, 'chars': '$v'}}]:
        base = {'$sqrt': operand}; divide = {'$divide': [1, '$zero']}
        expressions += [base, {'$cond': [True, 7, base]}, {'$cond': [False, base, 7]},
            {'$cond': ['$flag', base, 7]}, {'$and': [False, base]}, {'$or': [True, base]},
            {'$ifNull': ['$v', base]}, {'$add': [base, divide]}, {'$subtract': [base, divide]},
            {'$round': [base, divide]}, {'$concat': [base, divide]},
            {'$regexFind': {'input': 'a', 'regex': base, 'options': divide}}]
    return run(addresses, client, 'expression_sqrt_optimization',
        [(value, expr, mode, collection, batch) for value, expr, mode, collection, batch in
         product([4, None, -1], expressions, MODES, ['rows', 'empty'], [0, 101])])


def expression_sqrt_legacy(addresses, client):
    from expression_let_raw_cases import legacy
    cases = list(product(['undefined', 'symbol'], [False, True], MODES)); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = RawDatabase(connection.expression_sqrt_legacy); connection.drop_database(db.name); actual = []
            for kind, literal, mode in cases:
                value = None if kind == 'undefined' else '4'
                db.rows.delete_many({})
                db.command({'insert': 'rows', 'documents': [legacy({'_id': 0, 'v': value}, 'v', kind)]})
                operand = legacy({'$literal': value}, '$literal', kind) if literal else '$v'
                actual.append(observe(db, {'$sqrt': operand}, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_sqrt_updates(addresses, client):
    operands = ['$v', '$missing', '$$REMOVE', True, -1, Decimal128('1E-6176'),
                {'$size': '$v'}, {'$divide': ['$v', 0]}, {'$add': [None, '$v']}, [1, 2]]
    cases = list(product(operands, [False, True], [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument) as connection:
            db = RawDatabase(connection.expression_sqrt_updates); connection.drop_database(db.name); actual = []
            for operand, multi, upsert in cases:
                db.rows.delete_many({}); db.missing.delete_many({})
                db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate([Decimal128('2'), -1, 'x', None])])
                update = [{'$set': {'before': True}}, {'$set': {'r': {'$sqrt': operand}}}]
                def write(collection, **options):
                    reply = db.command({'update': collection, 'updates': [{'q': {}, 'u': update, **options}]})
                    return {**{key: reply[key] for key in ['n', 'nModified']},
                        'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                actual.append((write('rows', multi=multi), write('missing', upsert=upsert),
                    [row.raw.hex() for row in db.rows.find({}).sort('_id')],
                    [BSON.encode({'r': row.get('r'), 'before': row.get('before')}).hex()
                     for row in db.missing.find({})]))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_sqrt_unary_nulls(addresses, client):
    expressions = []
    for operator, operand in product(['$sqrt', '$abs', '$ceil', '$floor'],
            [{'$add': [None, '$zero']}, {'$trim': {'input': None, 'chars': '$v'}},
             {'$regexFind': {'input': None, 'regex': '$v'}}]):
        base = {operator: operand}; divide = {'$divide': [1, '$zero']}
        expressions += [base, {'$add': [base, divide]}, {'$subtract': [base, divide]},
            {'$round': [base, divide]}, {'$concat': [base, divide]},
            {'$indexOfBytes': [base, divide]}, {'$trim': {'input': base, 'chars': divide}},
            {'$replaceOne': {'input': 1, 'find': base, 'replacement': divide}},
            {'$regexFind': {'input': 'a', 'regex': base, 'options': divide}}]
    return run(addresses, client, 'expression_sqrt_unary_nulls',
        [(value, expr, mode, 'rows', 101) for value, expr, mode in product([4, None, 'a'], expressions, MODES)])


def expression_sqrt_regex_bindings(addresses, client):
    expressions = []
    nulls = [{'$add': [None, '$zero']}, {'$trim': {'input': None, 'chars': '$v'}},
             {'$regexFind': {'input': None, 'regex': '$v'}}]
    for unary, operand, operator, value, options in product(['$sqrt', '$abs', '$ceil', '$floor'],
            nulls, ['$regexFind', '$regexFindAll', '$regexMatch'],
            [None, 'a', '$v', {'$add': [None, '$zero']}], ['$v', None, {'$divide': [1, '$zero']}]):
        expressions.append({operator: {'input': value, 'regex': {unary: operand}, 'options': options}})
    return run(addresses, client, 'expression_sqrt_regex_bindings',
        [(value, expr, mode, 'rows', 101) for value, expr, mode in
         product([4, None, 'a'], expressions, ['aggregate', 'group', 'group_key', 'group_n'])])
