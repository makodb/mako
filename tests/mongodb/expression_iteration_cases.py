"""Array iteration, lexical scopes and execution order against MongoDB 8.0."""
from itertools import permutations, product
from bson import Decimal128, Int64
from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_let_cases import local, case
from expression_quantile_cases import read_expression
from expression_sequence_cases import MODES
from expression_unary_cases import PARSER_OPERANDS
from group_n_cases import traced

OPERATORS = ['$map', '$filter', '$reduce']
ROW = {'_id': 0, 'v': [1, 2, 3], 'n': 2, 'a': 7,
       'objects': [{'a': 1}, {'a': 2}], 'matrix': [[1, 2], [3]], 'limit': 2}


def iteration(operator, value='$v', body=None, **options):
    if operator == '$reduce':
        return {operator: {'input': value, 'initialValue': 0,
                           'in': '$$this' if body is None else body} | options}
    return {operator: {'input': value, 'as': 'x',
                       'cond' if operator == '$filter' else 'in': '$$x' if body is None else body} | options}


def observe(db, expression, mode, collection='rows', batch=101, **options):
    if mode in MODES[:3]: return read_expression(db, expression, mode, collection, batch, **options)
    group = ({'_id': expression, 'r': {'$sum': 1}} if mode.endswith('_key') else
             {'_id': {'v': '$v'}, 'r': {'$firstN': {'n': expression, 'input': '$v'}}} if mode.endswith('_n') else
             {'_id': None, 'r': {'$first': expression}})
    pipeline = ([{'$set': {'unused': 1}}] if mode.startswith('classic') else []) + [{'$group': group}]
    return traced(db, pipeline, collection, batch, **options)


def run(addresses, client, name, cases):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.rows.insert_one(ROW); db.create_collection('empty')
            actual, source = [], None
            for expression, mode, collection, batch, settings in cases:
                options = dict(settings); index = options.pop('source_value', None)
                if index != source:
                    db.rows.delete_many({})
                    row = ROW if index is None else ROW | {'v': BSON_VALUES[index]}
                    db.command({'insert': 'rows', 'documents': [row], 'bypassEmptyTsReplacement': True})
                    source = index
                actual.append(observe(db, expression, mode, collection, batch, **options))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_iteration_parser(addresses, client):
    expressions = []
    for op in OPERATORS:
        good = iteration(op)[op]
        expressions += [{op: operand} for operand in PARSER_OPERANDS]
        expressions += [{op: {k: v for k, v in good.items() if k != name}} for name in good]
        for name, value in product(list(good)+['unknown'],
                [None, True, 1, 'x', '', [], {}, '$$missing', {'$size': 1}, {'$makoUnknown': 1}]):
            expressions.append({op: good | {name: value}})
    return run(addresses, client, 'expression_iteration_parser',
               [case(expr, mode, collection, batch) for expr, mode, collection, batch
                in product(expressions, MODES[:3], ['rows', 'empty', 'missing'], [0, 101])])


def expression_iteration_names(addresses, client):
    names = ['', 'a', 'A', '_x', '1', 'a.b', 'a$b', 'a-b', 'a b', 'a_B2', 'é',
             'CURRENT', 'ROOT', 'NOW', 'REMOVE', 'CLUSTER_TIME', 'SEARCH_META', 'USER_ROLES', 'JS_SCOPE',
             None, False, 1, [], {}]
    expressions = [iteration(op, body='$$'+name if reference and isinstance(name, str) else 1, **{'as': name})
                   for op, name, reference in product(OPERATORS[:2], names, [False, True])]
    expressions += [{op: {'input': '$v', body: '$$this'}} for op, body in [('$map', 'in'), ('$filter', 'cond')]]
    return run(addresses, client, 'expression_iteration_names',
               [case(expr, mode) for expr, mode in product(expressions, MODES[:3])])


def expression_iteration_parse_order(addresses, client):
    bad = {'$makoUnknown': 1}; expressions = []
    for op in OPERATORS[:2]:
        body = 'cond' if op == '$filter' else 'in'
        fields = {'input': bad, 'as': 'A', body: '$$missing', 'unknown': 0}
        for names in [list(fields), list(fields)[:-1]]:
            expressions += [{op: {name: fields[name] for name in order}} for order in permutations(names)]
        expressions += [iteration(op, '$$x', '$$x'), iteration(op, '$v', '$$x', **{'as': 'a'})]
    fields = {'input': bad, 'initialValue': {'$size': 1}, 'in': '$$missing', 'unknown': 0}
    for names in [list(fields), list(fields)[:-1]]:
        expressions += [{'$reduce': {name: fields[name] for name in order}} for order in permutations(names)]
    expressions += [iteration('$reduce', '$$this', '$$value'), iteration('$reduce', '$v', '$$this', initialValue='$$value')]
    return run(addresses, client, 'expression_iteration_parse_order',
               [case(expr, mode) for expr, mode in product(expressions, MODES[:3])])


def expression_iteration_values(addresses, client):
    cases = []
    for index, value in enumerate(BSON_VALUES):
        for op, literal, shape, mode in product(OPERATORS, [False, True], ['identity', 'path', 'pair', 'type'], MODES):
            variable = '$$this' if op == '$reduce' else '$$x'
            body = {'identity': variable, 'path': variable+'.a', 'pair': [variable, variable],
                    'type': {'$type': variable}}[shape]
            expression = iteration(op, {'$literal': value} if literal else '$v', body)
            cases.append(case(expression, mode, source_value=index))
    return run(addresses, client, 'expression_iteration_values', cases)


def expression_iteration_scope(addresses, client):
    expressions = [
        iteration('$map', '$objects', ['$a', '$$CURRENT.a', '$$ROOT.a'], **{'as': 'CURRENT'}),
        iteration('$map', '$matrix', iteration('$map', '$$x', ['$$x', '$a'])),
        iteration('$map', '$v', local({'x': {'$add': ['$$x', 1]}, 'y': '$$x'}, ['$$x', '$$y'])),
        local({'x': [4, 5]}, iteration('$map', '$$x', '$$x')),
        local({'this': [4, 5], 'value': 9}, iteration('$reduce', '$$this', ['$$value', '$$this'], initialValue='$$value')),
        iteration('$map', '$v', iteration('$reduce', [1, 2], {'$add': ['$$value', '$$this', '$$x']})),
        iteration('$reduce', '$v', iteration('$map', [4, 5], ['$$this', '$$value', '$$x'])),
        iteration('$reduce', '$v', {'$add': ['$$value', '$$this']}),
        iteration('$reduce', '$v', {'$subtract': ['$$value', '$$this']}, initialValue=10),
        iteration('$filter', '$objects', '$a', **{'as': 'CURRENT'}),
        iteration('$filter', '$v', {'$gt': ['$$x', '$limit']}, limit='$limit'),
        local({'x': 1}, iteration('$filter', '$v', '$$x', limit='$$x')),
        iteration('$filter', '$v', '$$x', limit='$$x'),
        [iteration('$map', '$v', '$$x'), '$$x'],
        local({'x': 10}, [iteration('$map', '$v', '$$x'), '$$x']),
    ]
    return run(addresses, client, 'expression_iteration_scope',
               [case(expr, mode) for expr, mode in product(expressions, MODES)])


def expression_iteration_order(addresses, client):
    inputs = [None, '$missing', [], [0], [1], [1, 0], 0, {'$divide': ['$n', 0]}]
    expressions = []
    for op, value, body in product(OPERATORS, inputs,
            [1, '$missing', '$$REMOVE', {'$divide': ['$n', 0]}, {'$size': 1}]):
        expressions.append(iteration(op, value, body))
        if op == '$reduce': expressions.append(iteration(op, value, body, initialValue={'$divide': ['$n', 0]}))
    for op in OPERATORS:
        variable = '$$this' if op == '$reduce' else '$$x'
        expressions += [iteration(op, value, {'$divide': [1, variable]}) for value in [[0, 1], [1, 0], [1, 2]]]
    return run(addresses, client, 'expression_iteration_order',
               [case(expr, mode) for expr, mode in product(expressions, MODES)])


def expression_iteration_folding(addresses, client):
    expressions = []
    for op, value, body in product(OPERATORS, [None, [], '$v'], [1, {'$divide': [1, 0]}, {'$size': 1}]):
        expr = iteration(op, value, body)
        expressions += [expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}]
    return run(addresses, client, 'expression_iteration_folding',
               [case(expr, mode, collection) for expr, mode, collection
                in product(expressions, MODES[:3], ['rows', 'empty', 'missing'])])


def expression_iteration_limits_argument(addresses, client):
    limits = BSON_VALUES + [-1, 0, .5, 1.5, 2**31-1, Int64(2**31), Int64(2**32+1),
                            Decimal128('1.000000000000000000000000000000001'), '$missing', '$$REMOVE',
                            {'$divide': ['$n', 0]}, {'$size': 1}]
    expressions = [iteration('$filter', value, True, limit=limit)
                   for value, limit in product([None, [], '$v', 1], limits)]
    expressions += [iteration('$filter', [1, 0, 2], {'$divide': [1, '$$x']}, limit=limit) for limit in [1, 2, None]]
    return run(addresses, client, 'expression_iteration_limits_argument',
               [case(expr, mode) for expr, mode in product(expressions, MODES)])


def expression_iteration_api(addresses, client):
    good = iteration('$filter', limit=1)
    expressions = [good, iteration('$filter'), {'$cond': [True, 1, good]}, {'$ifNull': [1, good]}]
    fields = {'input': {'$makoUnknown': 1}, 'as': 'A', 'cond': '$$missing', 'limit': {'$makoUnknown': 1}, 'unknown': 1}
    for names in [list(fields), ['limit'], ['input', 'cond', 'limit']]:
        expressions += [{'$filter': {name: fields[name] for name in order}} for order in permutations(names)]
    return run(addresses, client, 'expression_iteration_api',
               [case(expr, mode, collection, apiVersion='1', apiStrict=strict)
                for expr, mode, collection, strict in product(expressions, MODES[:3], ['rows', 'empty'], [False, True])])
