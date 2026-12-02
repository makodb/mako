"""Array expressions in updates, variable bindings and composed pipelines."""
from itertools import product

from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from expression_math_cases import group_math
from expression_quantile_cases import read_expression
from group_n_cases import traced


def expressions(operand):
    return [{'$reverseArray': operand}, {'$concatArrays': [operand, [7]]},
            {'$concatArrays': [None, operand]}, {'$range': [operand, 4]},
            {'$range': [0, operand]}, {'$range': [0, 4, operand]}]


def expression_sequence_group_composition(addresses, client):
    operands = ['$v', '$missing', '$$REMOVE', {'$add': [None, '$v']},
                {'$subtract': [None, '$v']}, {'$divide': ['$v', None]},
                {'$cond': ['$v', None, 1]}, {'$ifNull': ['$missing', None]},
                {'$concatArrays': [None, '$v']}, {'$concatArrays': ['$v', None]}]
    values = [1, 1.5, None, 'x', [1, 2], {'a': 1}]
    cases = list(product(range(len(values)), operands, range(6), [False, True], ['key', 'first', 'n']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_group_composition
            connection.drop_database(db.name)
            actual, previous = [], None
            for index, operand, slot, classic, where in cases:
                if index != previous:
                    db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': values[index]})
                    previous = index
                actual.append(group_math(db, expressions(operand)[slot], classic, where))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_updates(addresses, client):
    operands = ['$v', '$missing', '$$REMOVE', True, Int64(-2**63), {'$size': '$v'},
                {'$divide': ['$v', 0]}, {'$add': [None, '$v']}, [1, 2], {'$size': 1}]
    cases = list(product([expr for operand in operands for expr in expressions(operand)], [False, True]))
    rows = [{'_id': 0, 'v': [1, 2]}, {'_id': 1, 'v': 2}, {'_id': 2, 'v': None}, {'_id': 3}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                pipeline = [{'$set': {'r': expr}}]
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': pipeline}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}], [{'$unset': 'v'}]]
    cases = list(product(prefixes, ['$v', '$x'], range(6), [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': [7]} for i, value in enumerate([[1, 2], 3, None, []])])
            actual = []
            for prefix, operand, slot, batch in cases:
                expr = expressions(operand)[slot]
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expr, 0]}}},
                                     {'$project': {'_id': 1, 'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_sequence_variables(addresses, client):
    cases = [(expr, {'x': value}) for value in [[], [1, 2], None, 2, Decimal128('2.0')]
             for expr in expressions('$$x')]
    cases += [('$$r', {'x': value, 'r': expr}) for value in [[1, 2], 2]
              for expr in expressions('$$x')]
    cases += [('$$r', {'r': expr}) for expr in expressions('$v')]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_sequence_variables
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 2})
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
