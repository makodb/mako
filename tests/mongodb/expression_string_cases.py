"""MongoDB 8.0 string expressions, planner phases and executor selection."""
from itertools import product
from bson import Code, Timestamp
from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_iteration_cases import observe
from expression_sequence_cases import MODES
from expression_unary_cases import PARSER_OPERANDS

OPERATORS = ['$concat', '$split', '$strcasecmp', '$toLower', '$toUpper']
VALUES = BSON_VALUES + ['', 'AbC', 'a\x00B', 'ÄÉΣİıß', '你好世界',
                        'a::b::::', '😀Aa', 'Iİıi', -0.0, 1.0000000000000002, 1e30, 1e-30]


def expression(op, value='$v'):
    return {op: value if op in OPERATORS[3:] else [value, ':' if op == '$split' else 'AbC']}


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.create_collection('empty'); previous = None; actual = []
            for expr, mode, index, collection, batch, options in cases:
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [{'_id': 0, 'v': VALUES[index], 'flag': True, 'zero': 0}],
                                'bypassEmptyTsReplacement': True})
                    previous = index
                actual.append(observe(db, expr, mode, collection, batch, **options))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def case(expr, mode='aggregate', index=0, collection='rows', batch=101, **options):
    return expr, mode, index, collection, batch, options


def expression_string_parser(addresses, client):
    expressions = [{op: args} for op, args in product(OPERATORS, PARSER_OPERANDS)]
    expressions += [{op: args} for op, args in product(OPERATORS,
                    [[{'$makoUnknown': 1}, 0, 0], [0, '$$unbound', 0], [0, {'$size': 1}, 0]])]
    return run(addresses, client, 'expression_string_parser',
               [case(expr, mode, collection=collection, batch=batch) for expr, mode, collection, batch
                in product(expressions, MODES[:3], ['rows', 'empty', 'missing'], [0, 101])])


def expression_string_values(addresses, client):
    cases = [case(expression(op, {'$literal': value} if literal else '$v'), mode, index)
             for index, value in enumerate(VALUES)
             for op, literal, mode in product(OPERATORS, [False, True], MODES)]
    return run(addresses, client, 'expression_string_values', cases)


def expression_string_order(addresses, client):
    error = {'$divide': [1, {'$ifNull': ['$zero', 0]}]}
    another = {'$mod': [1, {'$ifNull': ['$zero', 0]}]}
    operands = [None, '$missing', '$$REMOVE', 4, 'x', '$v', error, another]
    expressions = [{op: [left, right]} for op, left, right in product(OPERATORS[:3], operands, operands)]
    expressions += [{'$concat': args} for args in [[None, error, another], [error, None, another],
                   [another, error, None], [4, None, error], [None, 4, error], [error, 4, None]]]
    expressions += [expression(op, {'$cond': ['$flag', error, None]}) for op in OPERATORS[3:]]
    return run(addresses, client, 'expression_string_order',
               [case(expr, mode, VALUES.index('AbC')) for expr, mode in product(expressions, MODES)])


def expression_string_optimization(addresses, client):
    expressions = [{'$concat': args} for args in [[], ['$v'], ['$v', 'a', 'b'],
                   ['a', 'b', '$v', 'c', 'd'], ['$v', 1, None], ['$v', None, 1],
                   [1, None, '$v'], [None, 1, '$v'], [None, '$v', 1, 2],
                   ['$v', {'$concat': ['a', 'b', '$v']}, 'c'],
                   [{'$concat': ['$v', 'a']}, 'b', '$v'],
                   [None, {'$concat': ['$v', 1, 2]}]]]
    # Parsing either of these operators selects classic grouping even if folded
    # away; the surviving timestamp conversion makes that choice observable.
    for op in ['$split', '$strcasecmp']:
        for body in [{op: ['abc', 'b']}, {op: ['$v', 'b']}]:
            expressions += [{'$cond': [True, {'$toUpper': '$v'}, body]},
                            {'$cond': [False, body, {'$toLower': '$v'}]}]
    expressions += [{'$toUpper': {'$literal': Code('AbC')}},
                    {'$toLower': {'$literal': Timestamp(0, 0)}},
                    {'$strcasecmp': ['abc\x00x', 'ABC\x00y']},
                    {'$split': ['a\x00b\x00', '\x00']},
                    {'$split': ['aaa', 'aa']}, {'$split': ['', 'x']}]
    indices = [VALUES.index('AbC'), next(i for i, value in enumerate(VALUES) if isinstance(value, Timestamp))]
    return run(addresses, client, 'expression_string_optimization',
               [case(expr, mode, index, collection, batch) for expr, mode, index, collection, batch
                in product(expressions, MODES, indices, ['rows', 'empty'], [0, 101])])


def expression_string_bindings(addresses, client):
    expressions = []
    for op in OPERATORS:
        base = expression(op)
        expressions += [base, {'$let': {'vars': {'x': '$v'}, 'in': expression(op, '$$x')}},
                        {'$cond': ['$v', base, 1]}, {'$ifNull': [base, 1]},
                        {'$let': {'vars': {'x': '$v'}, 'in': {'$ifNull': [expression(op, '$$x'), 1]}}},
                        expression(op, '$$arg')]
    expressions += [{'$concat': [None, '$v']}, {'$concat': ['$v', None]},
                    {'$toLower': {'$ifNull': ['$missing', None]}}]
    return run(addresses, client, 'expression_string_bindings',
               [case(expr, mode, index, let={'arg': 'AbC'}) for expr, mode, index in
                product(expressions, MODES, [VALUES.index('AbC'), VALUES.index(''), 0])])


def expression_string_pruning(addresses, client):
    divide = {'$divide': [1, {'$ifNull': ['$zero', 0]}]}
    modulo = {'$mod': [1, {'$ifNull': ['$zero', 0]}]}
    nulls = [None, '$$REMOVE', {'$add': [None, '$v']}, {'$divide': [None, '$v']},
             {'$concat': [None, '$v']}, {'$concatArrays': [None, '$v']}]
    expressions = []
    for null, position, siblings in product(nulls, range(4),
            [['$v', divide, modulo], [divide, '$v', modulo], [modulo, divide, '$v']]):
        operands = siblings[:]; operands.insert(position, null)
        expressions.append({'$concat': operands})
    expressions += [{'$let': {'vars': {'x': divide}, 'in': {'$concat': operands}}}
                    for operands in [[None, '$$x'], ['$$x', None], ['$v', None, '$$x']]]
    return run(addresses, client, 'expression_string_pruning',
               [case(expr, mode, VALUES.index('AbC')) for expr, mode in product(expressions, MODES)])


def expression_string_arity(addresses, client):
    error = {'$divide': [1, {'$ifNull': ['$zero', 0]}]}
    cases=[]
    for arity in range(2,10):
        for null, failure, mode in product(range(arity),range(arity),['group','group_key','classic']):
            if null==failure:continue
            operands=['$v']*arity;operands[null]=None;operands[failure]=error
            cases.append(case({'$concat':operands},mode,VALUES.index('AbC')))
    return run(addresses,client,'expression_string_arity',cases)
