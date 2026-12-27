"""String lengths, byte/code-point ranges, and expression evaluation order."""
from itertools import product
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_string_cases import VALUES as STRING_VALUES
from expression_unary_cases import PARSER_OPERANDS

OPERATORS = ['$strLenBytes', '$strLenCP', '$substrBytes', '$substrCP', '$substr',
             '$indexOfBytes', '$indexOfCP']
VALUES = STRING_VALUES + [.9, -.9, 1.9, -1.9, Int64(2**31), Int64(-2**31-1),
    Int64(2**63-1), Int64(-2**63), float(2**63)]
VALUES += [Decimal128(value) for value in ['.9', '-.9', '.5', '1.5', '2.5', '-.5',
    '-1.5', '9223372036854775807.4', '9223372036854775807.5',
    '9223372036854775807.9', '-9223372036854775808.5', '-9223372036854775808.9',
    'NaN', 'sNaN', '-NaN', 'Infinity', '-Infinity']]
VALUES += ['abcabc', 'aé😀e\u0301z', 'a\0b\0', '🇺🇸x', 'aa:BB:']


def expression(op, value='$v', slot=0):
    if op.startswith('$strLen'): return {op: value}
    args = ['abcabc', 0, 3] if op.startswith('$substr') else ['abcabc', 'b', 0, 6]
    args[slot] = value
    return {op: args}


def case(expr, mode='aggregate', index=0, collection='rows', batch=101, **options):
    return expr, mode, index, collection, batch, options


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.create_collection('empty'); previous = None; actual = []
            for expr, mode, index, collection, batch, options in cases:
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': VALUES[index],
                        'zero': 0, 'flag': True}], 'bypassEmptyTsReplacement': True})
                    previous = index
                actual.append(observe(db, expr, mode, collection, batch, **options))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_string_position_parser(addresses, client):
    expressions = [{op: args} for op, args in product(OPERATORS, PARSER_OPERANDS)]
    expressions += [{op: args} for op, args in product(OPERATORS,
        [[{'$bad': 1}, 1, 1], [1, '$$unknown', 1], [1, 1, {'$size': 1}],
         ['abc', 'a', 0, 2, {'$bad': 1}], ['abc', 'a', 0, 2, {'$size': 1}]])]
    return run(addresses, client, 'expression_string_position_parser',
        [case(expr, mode, collection=collection, batch=batch)
         for expr, mode, collection, batch in product(expressions, MODES[:3],
                                                     ['rows', 'empty', 'missing'], [0, 101])])


def expression_string_position_values(addresses, client):
    cases = []
    for index, value in enumerate(VALUES):
        for op in OPERATORS:
            slots = range(1 if op.startswith('$strLen') else 3 if op.startswith('$substr') else 4)
            cases += [case(expression(op, {'$literal': value} if literal else '$v', slot), mode, index)
                      for slot, literal, mode in product(slots, [False, True], MODES)]
    return run(addresses, client, 'expression_string_position_values', cases)


def expression_string_position_unicode(addresses, client):
    cases = []
    for text in ['', 'abcabc', 'aé😀e\u0301z', 'a\0b\0', '你好世界', '🇺🇸x', 'aa:BB:']:
        index = VALUES.index(text)
        cases += [case({op: ['$v', start, length]}, mode, index)
                  for op, start, length, mode in product(OPERATORS[2:5], range(-1, 12),
                      [-1, 0, 1, 2, 3, 4, 12], ['aggregate', 'group'])]
        cases += [case({op: ['$v', token, start, end]}, mode, index)
                  for op, token, start, end, mode in product(OPERATORS[-2:],
                      ['', 'a', 'é', '😀', 'e\u0301', '\0', '你好', 'bc'],
                      [0, 1, 2, 3, 6, 12], [0, 1, 2, 3, 6, 12], ['aggregate', 'group'])]
    return run(addresses, client, 'expression_string_position_unicode', cases)


def expression_string_position_order(addresses, client):
    errors = [{'$divide': [1, '$zero']}, {'$mod': [1, '$zero']},
              {'$size': '$v'}, {'$strLenBytes': '$zero'}]
    expressions = []
    for op in OPERATORS[2:]:
        args = ['$v', 0, 2] if op.startswith('$substr') else ['$v', 'a', 0, 3]
        for left, right in product(range(len(args)), repeat=2):
            if left == right: continue
            for error in errors:
                copy = list(args); copy[left] = error; copy[right] = None
                expressions.append({op: copy})
            copy = list(args); copy[left] = errors[0]; copy[right] = errors[1]
            expressions.append({op: copy})
        if op.startswith('$index'):
            expressions += [{op: args} for args in [[None, errors[0]], ['$missing', errors[0]],
                ['$v', None, errors[0]], ['$v', errors[0], errors[1]],
                ['$v', 'a', None, -1], ['$v', 'a', -1, None],
                ['$v', 'a', errors[0], errors[1]], [None, '$v', errors[0], errors[1]],
                [{'$add': [None, '$zero']}, errors[0]]]]
    return run(addresses, client, 'expression_string_position_order',
        [case(expr, mode, VALUES.index(text)) for text, expr, mode in
         product(['abcabc', '', None], expressions, MODES)])


def expression_string_position_optimization(addresses, client):
    expressions = []
    for op in OPERATORS:
        base = expression(op)
        expressions += [base, {'$let': {'vars': {'x': '$v'}, 'in': expression(op, '$$x')}},
            {'$cond': [True, 1, base]}, {'$cond': [False, base, 1]},
            {'$cond': ['$flag', base, 1]}, {'$ifNull': [base, 1]},
            expression(op, '$missing'), expression(op, '$$REMOVE'), expression(op, '$$arg')]
        for value in ['abcabc', None, 0]:
            constant = expression(op, {'$literal': value})
            expressions += [{'$cond': [False, constant, '$v']},
                            {'$cond': [True, '$v', constant]}, {'$ifNull': ['$v', constant]}]
    return run(addresses, client, 'expression_string_position_optimization',
        [case(expr, mode, VALUES.index(text), collection, batch, let={'arg': 'abcabc'})
         for text, expr, mode, collection, batch in product(['abcabc', None], expressions,
                        MODES, ['rows', 'empty'], [0, 101])])


def expression_string_position_pruning(addresses, client):
    divide = {'$divide': [1, '$zero']}
    modulo = {'$mod': [1, '$zero']}
    inputs = ['$v', None, 1, 'abc', {'$add': [None, '$zero']}, '$$REMOVE']
    tokens = ['$v', None, 1, 'a', divide, '$$REMOVE', {'$add': [None, '$zero']}]
    starts = ['$zero', None, -1, 0, divide]
    ends = ['$zero', None, -1, 3, modulo]
    cases = [case({op: [text, token, start, end]}, mode, VALUES.index(value))
             for value, op, text, token, start, end, mode in product(['abcabc', None, 1],
                 OPERATORS[-2:], inputs, tokens, starts, ends, ['group', 'group_key', 'group_n'])]
    return run(addresses, client, 'expression_string_position_pruning', cases)


def expression_string_position_initializers(addresses, client):
    inputs = [{'$add': [None, '$zero']}, {'$divide': [None, '$zero']},
        {'$round': [None, '$zero']}, {'$concat': [None, '$v']},
        {'$indexOfBytes': [None, '$v']}, '$$REMOVE']
    tokens = [None, 1, 'a', '$v', '$$REMOVE', {'$add': [None, '$zero']}]
    bounds = [[], [0], [0, 3], ['$zero'], ['$zero', 3], [0, '$zero'], [None], [None, None]]
    expressions = [{op: [text, token] + limits}
                   for op, text, token, limits in product(OPERATORS[-2:], inputs, tokens, bounds)]
    return run(addresses, client, 'expression_string_position_initializers',
        [case(expr, mode, VALUES.index('abcabc')) for expr, mode in
         product(expressions, ['group', 'group_key', 'group_n'])])
