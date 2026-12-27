"""Trim parsing, whitespace, byte limits and native/classic evaluation order."""
from itertools import permutations, product
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_string_cases import VALUES as STRING_VALUES
from expression_unary_cases import PARSER_OPERANDS

OPERATORS = ['$trim', '$ltrim', '$rtrim']
VALUES = STRING_VALUES + [' abc ', ' aé😀\0 x aé😀 ', '\0\t x \u200a', '\u2028x\u2028']
MISSING = object()


def expression(op, value='$v', chars=MISSING):
    args = {'input': value}
    if chars is not MISSING: args['chars'] = chars
    return {op: args}


def case(expr, mode='aggregate', index=0, collection='rows', batch=101, **options):
    return expr, mode, index, collection, batch, options


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.create_collection('empty'); previous = None; actual = []
            for expr, mode, index, collection, batch, options in cases:
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': VALUES[index],
                        'zero': 0, 'flag': True, 'chars': ' aé😀\0'}], 'bypassEmptyTsReplacement': True})
                    previous = index
                actual.append(observe(db, expr, mode, collection, batch, **options))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)


def expression_trim_parser(addresses, client):
    operands = PARSER_OPERANDS + [{'input': '$v'}, {'chars': '$v'},
        {'input': '$v', 'chars': None}, {'input': '$v', 'unknown': 1}]
    for fields in [{'input': {'$bad': 1}, 'chars': '$$UNKNOWN', 'unknown': 1},
                   {'input': {'$size': 1}, 'chars': {'$bad': 1}},
                   {'chars': {'$size': 1}, 'unknown': 1}]:
        operands += [{key: fields[key] for key in keys} for keys in permutations(fields)]
    for name, value in product(['input', 'chars'], PARSER_OPERANDS):
        operands += [dict({'input': '$v', 'chars': ' '}, **{name: value})]
    return run(addresses, client, 'expression_trim_parser',
        [case({op: args}, mode, collection=collection, batch=batch)
         for op, args, mode, collection, batch in product(OPERATORS, operands, MODES[:3],
                                                         ['rows', 'empty', 'missing'], [0, 101])])


def expression_trim_values(addresses, client):
    cases = []
    for index, value in enumerate(VALUES):
        for op, slot, literal, mode in product(OPERATORS, range(3), [False, True], MODES):
            operand = {'$literal': value} if literal else '$v'
            expr = (expression(op, operand) if slot == 0 else expression(op, operand, ' aé😀\0')
                    if slot == 1 else expression(op, ' aaé😀aa ', operand))
            cases.append(case(expr, mode, index))
    return run(addresses, client, 'expression_trim_values', cases)


def expression_trim_order(addresses, client):
    divide = {'$divide': [1, '$zero']}; modulo = {'$mod': [1, '$zero']}
    length = {'$strLenBytes': '$zero'}
    inputs = ['$v', None, 1, ' abc ', '$$REMOVE', {'$add': [None, '$zero']}, divide, length]
    chars = ['$v', None, 1, ' a', '$$REMOVE', {'$add': [None, '$zero']}, modulo, length]
    return run(addresses, client, 'expression_trim_order',
        [case(expression(op, text, char), mode, VALUES.index(value))
         for value, op, text, char, mode in product([' abc ', None, 1], OPERATORS, inputs, chars, MODES)])


def expression_trim_optimization(addresses, client):
    expressions = []
    for op, chars in product(OPERATORS, [MISSING, '$chars', None, ' a', '$$REMOVE']):
        base = expression(op, chars=chars)
        expressions += [base, {'$let': {'vars': {'x': '$v'}, 'in': expression(op, '$$x', chars)}},
            {'$cond': [True, 1, base]}, {'$cond': [False, base, 1]},
            {'$cond': ['$flag', base, 1]}, {'$ifNull': [base, 1]}, expression(op, '$$arg', chars)]
        for value in [' abc ', None, 1]:
            constant = expression(op, {'$literal': value}, None if chars is not MISSING else MISSING)
            expressions += [{'$cond': [False, constant, '$v']}, {'$cond': [True, '$v', constant]},
                            {'$ifNull': ['$v', constant]}]
    return run(addresses, client, 'expression_trim_optimization',
        [case(expr, mode, VALUES.index(value), collection, batch, let={'arg': ' abc '})
         for value, expr, mode, collection, batch in product([' abc ', None], expressions,
                    MODES, ['rows', 'empty'], [0, 101])])


def expression_trim_initializers(addresses, client):
    inputs = [{'$add': [None, '$zero']}, {'$divide': [None, '$zero']},
        {'$round': [None, '$zero']}, {'$concat': [None, '$v']},
        {'$indexOfBytes': [None, '$v']}, '$$REMOVE']
    chars = [MISSING, None, 1, 'a', '$v', '$$REMOVE', {'$add': [None, '$zero']}]
    return run(addresses, client, 'expression_trim_initializers',
        [case(expression(op, text, char), mode, VALUES.index(' abc '))
         for op, text, char, mode in product(OPERATORS, inputs, chars, ['group', 'group_key', 'group_n'])])


def expression_trim_unicode(addresses, client):
    points = list(range(0x22)) + [0x85, 0xa0, 0x1680, 0x180e] + list(range(0x2000, 0x2010))
    points += [0x2028, 0x2029, 0x202f, 0x205f, 0x3000, 0xfeff, 0x1f600]
    cases = []
    for point in points:
        char = chr(point)
        for text, op, custom, mode in product([char+'X'+char, char*3, char+' X '+char],
                                              OPERATORS, [False, True], ['aggregate', 'group']):
            cases.append((text, char, expression(op, '$v', '$chars' if custom else MISSING), mode))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_trim_unicode; connection.drop_database(db.name); actual = []
            for text, chars, expr, mode in cases:
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': text, 'chars': chars})
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases); expected = actual; connection.drop_database(db.name)
    return len(cases)
