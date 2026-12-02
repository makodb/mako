"""Lexical bindings, parser precedence and classic/newer group execution."""
from itertools import product

from pymongo.server_api import ServerApi
from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_unary_cases import PARSER_OPERANDS
from expression_sequence_cases import observe, MODES
from expression_quantile_cases import read_expression
from expression_set_cases import unordered_result

ROW = {'_id': 0, 'a': 7, 'b': 8, 'v': {'a': 1, 'b': 2}, 'n': 1,
       'items': [{'a': 1}, {'a': 2}, None]}
VALUES = [1, None, '$a', '$missing', '$$REMOVE', {'$divide': [1, 0]},
          {'$divide': ['$n', 0]}, {'$getField': {'field': 'a', 'input': {'$divide': [1, 0]}}}]


def local(variables, body):
    return {'$let': {'vars': variables, 'in': body}}


def case(expression, mode, collection='rows', batch=101, **options):
    return expression, mode, collection, batch, options


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection, client(address) as writer:
            db = connection[name]
            connection.drop_database(db.name)
            db.rows.insert_one(ROW); db.create_collection('empty')
            actual, source = [], None
            for expression, mode, collection, batch, settings in cases:
                options = dict(settings)
                index = options.pop('source_value', None)
                set_result = options.pop('set_result', False)
                if index != source:
                    db.rows.delete_many({})
                    row = ROW if index is None else ROW | {'v': BSON_VALUES[index]}
                    writer[name].command({'insert': 'rows', 'documents': [row], 'bypassEmptyTsReplacement': True})
                    source = index
                trace = (read_expression(db, expression, mode, collection, batch, **options)
                         if mode in MODES[:3] else observe(db, expression, mode))
                actual.append(unordered_result(trace, mode) if set_result else trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_let_parser(addresses, client):
    operands = list(PARSER_OPERANDS) + [{'vars': {}}, {'in': 1}, {'vars': {}, 'in': 1},
        {'vars': {'x': '$a'}, 'in': '$$x'}, {'vars': {}, 'in': 1, 'extra': 0},
        {'vars': None, 'in': 1}, {'vars': [], 'in': 1}, {'vars': [1, 2], 'in': 1}]
    cases = [case({'$let': operand}, mode, collection, batch)
             for operand, mode, collection, batch in product(operands, MODES[:3], ['rows', 'empty', 'missing'], [0, 101])]
    return run(addresses, client, 'expression_let_parser', cases)


def expression_let_names(addresses, client):
    names = ['', 'a', 'A', '_x', '1', 'a.b', 'a$b', 'a-b', 'a b', 'a_B2', 'é',
             'CURRENT', 'ROOT', 'NOW', 'REMOVE', 'CLUSTER_TIME', 'SEARCH_META', 'USER_ROLES', 'JS_SCOPE']
    cases = [case(local({name: '$v'}, '$$'+name if body == 'ref' else body), mode)
             for name, mode, body in product(names, MODES[:3], [1, 'ref'])]
    return run(addresses, client, 'expression_let_names', cases)


def expression_let_parse_order(addresses, client):
    bad = {'$makoUnknownExpression': 1}
    variables = [{'A': 1, 'x': bad}, {'A': bad}, {'x': bad, 'A': 1}, {'x': '$$missing'},
                 {'x': 1, 'y': '$$x'}, [bad]]
    cases = [case(local(variables, body), mode)
             for variables, body, mode in product(variables, [1, bad, '$$missing'], MODES[:3])]
    return run(addresses, client, 'expression_let_parse_order', cases)


def expression_let_scope(addresses, client):
    expressions = [local({}, '$a'), local({'x': '$a'}, '$$x'), local({'x': '$v'}, '$$x.a'),
        local({'x': '$items'}, '$$x.a'), local({'x': '$a'}, local({'x': {'$add': ['$$x', 1]}}, '$$x')),
        local({'x': '$a'}, local({'x': '$b', 'y': '$$x'}, ['$$x', '$$y'])),
        local({'x': '$a'}, [local({'x': '$b'}, '$$x'), '$$x']),
        local({'x': '$a'}, ['$$x', local({'x': '$b'}, '$$x'), '$$x']),
        local({'x': '$missing'}, '$$x'), local({'x': '$$REMOVE'}, ['$$x', 1]),
        local({'CURRENT': '$v'}, ['$a', '$$CURRENT.a', '$$ROOT.a']),
        local({'CURRENT': '$items'}, ['$a', '$$CURRENT.a', '$$ROOT.a']),
        local({'CURRENT': '$missing'}, ['$a', '$$CURRENT', '$$ROOT.a']),
        local({'CURRENT': '$v'}, local({'CURRENT': '$$ROOT'}, ['$a', '$$CURRENT.a', '$$ROOT.a']))]
    return run(addresses, client, 'expression_let_scope', [case(expr, mode) for expr, mode in product(expressions, MODES)])


def expression_let_order(addresses, client):
    cases = [case(local({'a': a, 'b': b} if not reverse else {'b': b, 'a': a}, ['$$a', '$$b']), mode)
             for a, b, reverse, mode in product(VALUES, VALUES, [False, True], MODES)]
    return run(addresses, client, 'expression_let_order', cases)


def expression_let_folding(addresses, client):
    cases = [case(local({'x': value}, body), mode, collection)
             for value, body, mode, collection in product(VALUES, [1, '$$x', {'$cond': [True, 1, '$$x']}],
                                                         MODES[:3], ['rows', 'empty', 'missing'])]
    return run(addresses, client, 'expression_let_folding', cases)


def expression_let_variables(addresses, client):
    expressions = [local({'x': '$$x'}, '$$x'), local({'x': {'$add': ['$$x', 1]}}, '$$x'),
        local({'CURRENT': '$v'}, ['$a', '$$ROOT.a', '$$x']),
        local({'x': '$a'}, local({'x': '$$x', 'y': '$$x'}, ['$$x', '$$y']))]
    cases = [case(expr, mode, let={'x': 12}) for expr, mode in product(expressions, MODES[:3])]
    return run(addresses, client, 'expression_let_variables', cases)


def expression_let_values(addresses, client):
    cases = [case(local({'x': operand}, body), mode, source_value=index)
             for index, value in enumerate(BSON_VALUES)
             for operand, body, mode in product(['$v', {'$literal': value}], ['$$x', '$$x.a', ['$$x', '$$x']], MODES)]
    return run(addresses, client, 'expression_let_values', cases)


def expression_let_unused(addresses, client):
    values = VALUES + [{'$size': 1}]
    bodies = [1, None, False, {}, [], '$$x', {'$add': ['$$x', 1]}, {'v': '$$x'},
        {'$cond': [True, 1, '$$x']}, {'$ifNull': [1, '$$x']}, {'$ifNull': ['$$x', 1]}, {'$cond': [False, '$$x', 1]}]
    cases = [case(local({'x': value}, body), mode) for value, body, mode in product(values, bodies, MODES)]
    return run(addresses, client, 'expression_let_unused', cases)


def expression_let_classification(addresses, client):
    cases = []
    for variables, body, mode in product([{}, {'x': 1}, {'x': 'a'}], [1, None, {}, [], False, 'a'], MODES):
        expr = local(variables, body)
        for wrapped in [expr, {'$ifNull': [expr, 1]}, {'$add': [expr, 1]},
                        {'$getField': {'field': expr, 'input': {'$literal': {'a': 7}}}},
                        {'$setField': {'field': expr, 'input': {}, 'value': 1}}]:
            cases.append(case(wrapped, mode))
    return run(addresses, client, 'expression_let_classification', cases)


def expression_let_execution(addresses, client):
    values = [{'$divide': ['$n', 0]}, {'$subtract': ['$n', 'x']}, {'$mod': ['$n', 0]}]
    bodies = []
    for condition in [{'$gt': ['$n', 0]}, {'$lt': ['$n', 0]}]:
        bodies += [{'$cond': [condition, 1, '$$x']}, {'$cond': [condition, 1, ['$$x', '$$x']]},
                   {'$cond': [condition, '$$x', '$$x']}]
    bodies += [{'$ifNull': ['$a', '$$x']}, {'$ifNull': ['$missing', '$$x']},
               local({'y': '$$x'}, 1), local({'y': '$$x'}, '$$y'),
               local({'y': '$$x'}, {'$cond': [{'$gt': ['$n', 0]}, 1, ['$$y', '$$y']]}),
               local({'y': '$$x'}, ['$$y', '$$y'])]
    cases = [case(local({'x': value}, body), mode) for value, body, mode in product(values, bodies, MODES)]
    return run(addresses, client, 'expression_let_execution', cases)
