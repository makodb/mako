"""All-match byte replacement, operand binding and deferred evaluation."""
from raw_bson_string_cases import RawDatabase
from bson.raw_bson import RawBSONDocument
from itertools import permutations, product
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_string_cases import VALUES as STRING_VALUES
from expression_unary_cases import PARSER_OPERANDS

TEXTS = ['', 'abcabc', 'aaaaa', 'aé😀e\u0301z', 'a\0b\0', '你好世界', '🇺🇸x', 'aa:BB:']
VALUES = STRING_VALUES + TEXTS


def expression(value='$v', find='b', replacement='X'):
    return {'$replaceAll': {'input': value, 'find': find, 'replacement': replacement}}


def case(expr, mode='aggregate', index=0, collection='rows', batch=101, **options):
    return expr, mode, index, collection, batch, options


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace', socketTimeoutMS=600000) as connection:
            db = RawDatabase(connection[name]); connection.drop_database(db.name)
            db.create_collection('empty'); previous = None; actual = []
            for expr, mode, index, collection, batch, options in cases:
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': VALUES[index],
                        'zero': 0, 'flag': True}], 'bypassEmptyTsReplacement': True})
                    previous = index
                actual.append(observe(db, expr, mode, collection, batch, **options))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_parser(addresses, client):
    good = expression()['$replaceAll']; operands = PARSER_OPERANDS[:]
    for count in [1, 2]:
        operands += [{key: good[key] for key in keys} for keys in permutations(good, count)]
    for name, value in product(list(good)+['unknown'], PARSER_OPERANDS):
        operands.append(good | {name: value})
    fields = {'input': {'$bad': 1}, 'find': '$$UNKNOWN', 'replacement': {'$size': 1}, 'unknown': 1}
    operands += [{key: fields[key] for key in keys} for keys in permutations(fields)]
    fields = {'input': {'$size': 1}, 'find': {'$divide': [1, 0]}, 'replacement': '$$UNKNOWN'}
    operands += [{key: fields[key] for key in keys} for keys in permutations(fields)]
    return run(addresses, client, 'expression_replace_all_parser',
        [case({'$replaceAll': args}, mode, collection=collection, batch=batch)
         for args, mode, collection, batch in product(operands, MODES[:3],
                                                     ['rows', 'empty', 'missing'], [0, 101])])


def expression_replace_all_values(addresses, client):
    cases = []
    for index, value in enumerate(VALUES):
        for slot, literal, mode in product(range(3), [False, True], MODES):
            args = ['abcabc', 'b', 'X']; args[slot] = {'$literal': value} if literal else '$v'
            cases.append(case(expression(*args), mode, index))
    return run(addresses, client, 'expression_replace_all_values', cases)


def expression_replace_all_unicode(addresses, client):
    return run(addresses, client, 'expression_replace_all_unicode',
        [case(expression('$v', find, replacement), mode, VALUES.index(text))
         for text, find, replacement, mode in product(TEXTS,
            ['', 'a', 'aa', 'abc', 'é', 'e\u0301', '😀', '\0', '你好'], ['', 'X', 'é😀', '\0'], MODES)])


def expression_replace_all_order(addresses, client):
    operands = ['$v', None, 1, 'abc', '$$REMOVE', {'$add': [None, '$zero']},
                {'$divide': [1, '$zero']}, {'$mod': [1, '$zero']}]
    return run(addresses, client, 'expression_replace_all_order',
        [case(expression(*args), mode, VALUES.index(value)) for value, args, mode in
         product(['abcabc', None, 1], product(operands, repeat=3), MODES)])


def expression_replace_all_optimization(addresses, client):
    expressions = []
    args = [['$v', 'a', 'X'], [None, 1, 1], [1, 1, 1], ['abc', 'a', 'X'],
            [None, 'a', 'X'], ['abc', '', 'X'], [{'$divide': [1, 0]}, 'a', 'X'],
            ['$v', {'$size': 1}, 'X'], ['$v', 'a', {'$split': ['abc', 'b']}]]
    for parts in args:
        base = expression(*parts)
        expressions += [base, {'$cond': [True, 7, base]}, {'$cond': [False, base, 7]},
            {'$cond': ['$flag', base, 7]}, {'$and': [False, base]}, {'$or': [True, base]},
            {'$ifNull': ['$v', base]}]
    expressions += [expression('$$arg'),
        {'$let': {'vars': {'x': '$v', 'y': 'a'}, 'in': expression('$$x', '$$y')}},
        {'$let': {'vars': {'x': expression()}, 'in': '$v'}},
        {'$isNumber': expression('abc', 'a', 'X')},
        {'$isArray': expression(None, 1, 1)}]
    return run(addresses, client, 'expression_replace_all_optimization',
        [case(expr, mode, VALUES.index(value), collection, batch, let={'arg': 'abcabc'})
         for value, expr, mode, collection, batch in product(['abcabc', None], expressions,
                                                             MODES, ['rows', 'empty'], [0, 101])])


def expression_replace_all_initializers(addresses, client):
    nulls = [None, '$$REMOVE', {'$add': [None, '$zero']}, {'$divide': [None, '$zero']},
             {'$concat': [None, '$v']}, {'$trim': {'input': None, 'chars': '$v'}},
             {'$indexOfBytes': [None, '$v']}]
    expressions = []
    for slot, null, left, right in product(range(3), nulls, [None, 'abc', 1, '$v', '$$REMOVE'],
                                         [None, 'abc', 1, '$v', '$$REMOVE']):
        args = [left, right]; args.insert(slot, null); expressions.append(expression(*args))
    return run(addresses, client, 'expression_replace_all_initializers',
        [case(expr, mode, VALUES.index('abcabc')) for expr, mode in
         product(expressions, ['group_n', 'classic_n'])])


def expression_replace_all_nested(addresses, client):
    inners = []
    nulls = [None, {'$add': [None, '$zero']}, '$$REMOVE']
    for slot, value, sibling in product(range(3), nulls, ['literal', '$v', 1, '$$REMOVE']):
        args = ['abc', 'a', 'X']; args[slot] = value
        if sibling != 'literal': args[(slot+1) % 3] = sibling
        inners.append(expression(*args))
    divide = {'$divide': [1, '$zero']}; expressions = []
    for inner in inners:
        expressions += [inner, expression(1, inner, divide), expression(1, divide, inner),
            expression(inner, 1, divide), {'$concat': [inner, divide]},
            {'$trim': {'input': inner, 'chars': divide}}, {'$indexOfBytes': [inner, divide]},
            {'$indexOfCP': [inner, divide]}, {'$add': [inner, divide]},
            {'$subtract': [inner, divide]}, {'$round': [inner, divide]}]
    return run(addresses, client, 'expression_replace_all_nested',
        [case(expr, mode, VALUES.index(value)) for value, expr, mode in
         product(['abcabc', None, 1], expressions, MODES)])
