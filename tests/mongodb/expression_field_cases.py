"""Literal field access and mutation, deferred evaluation and BSON forms."""
from itertools import product

from bson import BSON
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from comparison_cases import values as BSON_VALUES
from expression_sequence_cases import MODES, observe
from expression_quantile_cases import read_expression
from expression_unary_cases import PARSER_OPERANDS

OPERATORS = ['$getField', '$setField', '$unsetField']
ROW = {'_id': 0, 'a': 7, 'a.b': 8, '$a': 9, 'é': 10, '': 11,
       'field': 'a', 'v': {'a': [1], 'b': 2}, 'n': 1}


def field_expression(op, field='a', operand='$v', value='$n'):
    body = {'field': field, 'input': operand}
    if op == '$setField': body['value'] = value
    return {op: body}


def expression_field_parser(addresses, client):
    operands = list(PARSER_OPERANDS) + [
        {'field': 'a'}, {'input': '$v'}, {'field': 'a', 'input': '$v'},
        {'field': 'a', 'input': '$v', 'value': 3}, {'field': 'a', 'value': 3},
        {'input': '$v', 'value': 3}, {'field': 'a', 'input': '$v', 'extra': 1},
        {'$literal': 'a'}, {'field': {'$add': [1, 2]}, 'input': '$v', 'value': 3},
        {'field': {'$cond': [True, 'a', 'b']}, 'input': '$v', 'value': 3}]
    cases = list(product(OPERATORS, operands, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_field_parser
            connection.drop_database(db.name); db.rows.insert_one(ROW); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_keys(addresses, client):
    keys = ['', 'a', 'a.b', '$a', 'é', 'a\0b', 'x'*1024, None, 1, [], {}]
    expressions = []
    for key in keys:
        expressions += [{'$getField': {'$literal': key}}]
        expressions += [field_expression(op, {'$literal': key}) for op in OPERATORS]
    cases = list(product(expressions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_keys
            connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = [observe(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_unknown_children(addresses, client):
    unknown = {'$makoUnknownExpression': 1}
    expressions = [field_expression(op, field=unknown) for op in OPERATORS]
    expressions += [field_expression(op, operand=unknown) for op in OPERATORS]
    expressions += [field_expression('$setField', value=unknown), {'$getField': unknown}]
    cases = list(product(expressions, MODES[:3], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_field_unknown_children
            connection.drop_database(db.name); db.rows.insert_one(ROW); db.create_collection('empty')
            actual = [read_expression(db, expr, mode, collection, batch)
                      for expr, mode, collection, batch in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_values(addresses, client):
    cases = list(product(range(len(BSON_VALUES)), OPERATORS, [False, True], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_values
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, op, literal, mode in cases:
                value = BSON_VALUES[index]
                if index != previous:
                    db.rows.delete_many({})
                    db.command({'insert': 'rows', 'documents': [ROW | {'v': value}], 'bypassEmptyTsReplacement': True})
                    previous = index
                operand = {'$literal': value} if literal else '$v'
                actual.append(observe(db, field_expression(op, operand=operand), mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_order(addresses, client):
    inputs = ['$v', '$missing', '$$REMOVE', None, 1, {}, [], {'$divide': ['$n', 0]}, {'$divide': [1, 0]}]
    fields = ['a', '$field', '$$REMOVE', '$$x', {'$literal': '$a'}, {'$add': [1, 2]},
              {'$divide': [1, 0]}, {'$cond': [True, 'a', 'b']}, None]
    values = ['$missing', '$$REMOVE', None, '$n', {'$divide': ['$n', 0]}, {'$divide': [1, 0]}]
    expressions = [field_expression(op, field, operand, {'$divide': ['$n', 0]})
                   for op, operand, field in product(OPERATORS, inputs, fields)]
    expressions += [field_expression('$setField', operand=operand, value=value) for operand, value in product(inputs, values)]
    cases = list(product(expressions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_order
            connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = [observe(db, expr, mode) for expr, mode in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_folding(addresses, client):
    expressions = []
    for op, operand in product(OPERATORS, ['$missing', 1, {'$divide': [1, 0]}, {}]):
        expr = field_expression(op, operand=operand, value={'$divide': [1, 0]})
        expressions += [expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}]
    cases = list(product(expressions, MODES[:3] + ['group', 'group_n'], ['rows', 'empty', 'missing']))
    expected = None
    from group_n_cases import traced
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_folding
            connection.drop_database(db.name); db.rows.insert_one(ROW); db.create_collection('empty')
            actual = []
            for expr, mode, collection in cases:
                if mode in MODES[:3]: actual.append(read_expression(db, expr, mode, collection))
                else:
                    group = {'_id': None, 'r': {'$first': expr}} if mode == 'group' else {'_id': {'v': '$v'}, 'r': {'$firstN': {'n': expr, 'input': '$v'}}}
                    actual.append(traced(db, [{'$group': group}], collection))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_mutations(addresses, client):
    inputs = ['$v', {'$literal': {'a': 1, 'b': 2}}, {'a': '$missing', 'b': '$n'},
              {'a': '$n', 'b': '$missing'}, {}, {'$arrayToObject': [[['a', '$n'], ['b', '$n']]]}]
    actions = [[('a', '$$REMOVE'), ('a', '$n')], [('z', '$$REMOVE'), ('y', '$n'), ('z', '$n')],
               [('a', '$n'), ('a', '$$REMOVE')], [('b', '$$REMOVE'), ('c', '$n'), ('b', '$n')],
               [('a', '$$REMOVE'), ('a', '$$REMOVE')], [('a', None), ('a', '$missing')]]
    cases = list(product(inputs, actions, MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_mutations
            connection.drop_database(db.name); db.rows.insert_one(ROW)
            actual = []
            for operand, actions, mode in cases:
                for key, value in actions: operand = field_expression('$setField', key, operand, value)
                actual.append(observe(db, operand, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_raw(addresses, client):
    cases = list(product(['undefined', 'symbol'], ['field', 'input', 'value'], MODES))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_raw
            connection.drop_database(db.name)
            actual = []
            for kind, position, mode in cases:
                row = {'_id': 0, 'field': 'a', 'input': {'a': 1}, 'value': 2}
                row[position] = None if kind == 'undefined' else 'a'
                raw = BSON.encode(row)
                old, new = (b'\x0a', b'\x06') if kind == 'undefined' else (b'\x02', b'\x0e')
                raw = raw.replace(old+position.encode()+b'\0', new+position.encode()+b'\0')
                db.rows.delete_many({}); db.rows.insert_one(RawBSONDocument(raw))
                actual.append([observe(db, field_expression(op, '$field' if op == '$getField' else 'a', '$input', '$value'), mode) for op in OPERATORS])
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)*3
