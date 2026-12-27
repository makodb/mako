"""Regex expressions across parser phases, BSON values and execution engines."""
from itertools import permutations, product
from bson import Regex
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_string_cases import VALUES as STRING_VALUES
from expression_unary_cases import PARSER_OPERANDS
from raw_bson_string_cases import RawDatabase

OPERATORS = ['$regexFind', '$regexFindAll', '$regexMatch']
ABSENT = object()
TEXTS = ['', 'abcabc', 'aaab', 'aé😀e\u0301z', 'a\0b\0', '你好世界', 'abc\nABC', 'bb']
VALUES = STRING_VALUES + TEXTS + [Regex('a', 'i'), Regex('a', ''), Regex('(', '')]


def value_index(value):
    return next(index for index, item in enumerate(VALUES) if type(item) is type(value) and item == value)


def expression(operator, value='$v', regex='a', options=ABSENT):
    fields = {'input': value, 'regex': regex}
    if options is not ABSENT: fields['options'] = options
    return {operator: fields}


def case(expr, mode='aggregate', index=0, collection='rows', batch=101, **options):
    return expr, mode, index, collection, batch, options


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument,
                    unicode_decode_error_handler='replace', socketTimeoutMS=600000) as connection:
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


def expression_regex_parser(addresses, client):
    arguments = PARSER_OPERANDS[:]
    good = {'input': '$v', 'regex': 'a', 'options': 'i'}
    for count in [1, 2]:
        arguments += [{name: good[name] for name in keys} for keys in permutations(good, count)]
    for name, value in product(list(good)+['unknown'], PARSER_OPERANDS):
        arguments.append(good | {name: value})
    fields = {'input': {'$bad': 1}, 'regex': '$$UNKNOWN', 'options': {'$size': 1}, 'unknown': 1}
    arguments += [{name: fields[name] for name in keys} for keys in permutations(fields)]
    return run(addresses, client, 'expression_regex_parser',
        [case({op: fields}, mode, collection=collection, batch=batch) for
         op, fields, mode, collection, batch in product(OPERATORS, arguments, MODES[:3],
                                                       ['rows', 'empty', 'missing'], [0, 101])])


def expression_regex_values(addresses, client):
    cases = []
    for index, value in enumerate(VALUES):
        for op, slot, literal, mode in product(OPERATORS, range(3), [False, True], MODES):
            args = ['aba', 'a', '']; args[slot] = {'$literal': value} if literal else '$v'
            cases.append(case(expression(op, *args), mode, index))
    return run(addresses, client, 'expression_regex_values', cases)


def expression_regex_matches(addresses, client):
    patterns = ['', 'a', 'a*', 'a+', 'a|ab', 'a(?=b)', '(?<=a)b', '(a)(b)?', '(a)|(b)',
                '^|$', r'\w+', r'\p{L}+', '(?i)abc', '.', r'\C', Regex('abc', 'i')]
    return run(addresses, client, 'expression_regex_matches',
        [case(expression(op, '$v', pattern, options), mode, value_index(text))
         for text, pattern, options, op, mode in product(TEXTS, patterns,
            [ABSENT, 'i', 'm', 's', 'x'], OPERATORS, MODES)])


def expression_regex_order(addresses, client):
    operands = ['$v', None, 1, 'a', '$$REMOVE', {'$add': [None, '$zero']},
                {'$divide': [1, '$zero']}]
    return run(addresses, client, 'expression_regex_order',
        [case(expression(op, *args), mode, value_index(value)) for value, args, op, mode
         in product(['abcabc', None, 1], product(operands, repeat=3), OPERATORS, MODES)])


def expression_regex_optimization(addresses, client):
    expressions = []
    args = [['$v', 'a', ''], [None, 1, 1], [1, 'a', ''], ['abc', '(', ''], ['abc', 'a', 'q'],
            ['abc', None, 'q'], ['abc', Regex('a', 'i'), None], ['abc', Regex('a', 'i'), ''],
            ['abc', 'a\0', ''], ['abc', 'a', '\0'], ['abc', 'a', ABSENT]]
    for op, parts in product(OPERATORS, args):
        base = expression(op, *parts)
        expressions += [base, {'$cond': [True, 7, base]}, {'$cond': [False, base, 7]},
            {'$cond': ['$flag', base, 7]}, {'$and': [False, base]}, {'$or': [True, base]},
            {'$ifNull': ['$v', base]}, {'$isArray': base}, {'$isNumber': base}]
    return run(addresses, client, 'expression_regex_optimization',
        [case(expr, mode, value_index(value), collection, batch) for value, expr, mode, collection, batch
         in product(['abcabc', None], expressions, MODES, ['rows', 'empty'], [0, 101])])
