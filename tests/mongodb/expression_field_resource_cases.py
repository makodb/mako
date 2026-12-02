"""Field mutation preserves shared values, depth and allocation boundaries."""
from itertools import product
from aggregate_cases import compare
from expression_field_cases import OPERATORS, field_expression
from group_n_cases import traced


def expression_field_limits(addresses, client):
    cases = list(product(OPERATORS, ['aggregate', 'group'], [-1, 0, 1], [True]))
    cases += list(product(OPERATORS, ['aggregate', 'group'], [1], [False]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_field_limits
            connection.drop_database(db.name)
            actual = []
            for op, mode, offset, wrapped in cases:
                # 257 slots retain a 16384-byte classic layout. The source
                # object constructor remains below the measured output limit.
                payload = (2**31 - 1 - 16541 - 64) // 256 - 24
                padding = 2**31 - 1 - 16541 - 256*(payload+24) + offset
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'x'*payload, 'pad': 'p'*padding})
                source = {f'f{i:03}': '$v' for i in range(256)}
                computed = {'$arrayToObject': {'$objectToArray': source}}
                expr = field_expression('$setField', 'pad', computed, '$pad')
                if op == '$unsetField':
                    expr = field_expression('$unsetField', 'gone', field_expression('$setField', 'gone', expr, {'$literal': 'z'*1024}))
                elif op == '$getField':
                    expr = field_expression('$getField', 'payload', field_expression('$setField', 'payload', {}, expr))
                checked = {'$isArray': {'$concatArrays': [[expr]]} if wrapped else expr}
                pipeline = ([{'$project': {'_id': 0, 'r': checked}}] if mode == 'aggregate' else
                            [{'$group': {'_id': None, 'r': {'$first': checked}}}])
                result = traced(db, pipeline)
                errors = [entry for entry in result if 'error' in entry]
                assert bool(errors) == (wrapped and offset > 0), (op, mode, offset, wrapped, result)
                if errors: assert errors[0][2] == 146, errors
                actual.append(result)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_shared(addresses, client):
    cases = list(product(['object', 'array'], [5, 10, 20], OPERATORS))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_field_shared
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x'*1024})
            actual = []
            for kind, depth, op in cases:
                value = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                pipeline = [{'$replaceWith': {'v': value}} for _ in range(depth)]
                expr = field_expression('$setField', 'payload', {}, '$v')
                if op == '$getField':
                    expr = field_expression('$getField', 'payload', expr)
                    checked = {'$isArray': expr}
                else:
                    if op == '$unsetField': expr = field_expression(op, 'unused', expr)
                    checked = {'$size': {'$objectToArray': expr}}
                pipeline += [{'$project': {'_id': 0, 'r': checked}}]
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_field_depth(addresses, client):
    cases = list(product(OPERATORS, [90, 97, 98, 99, 100, 101], [0, 1, 101], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_field_depth
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': {'a': 1}, 'n': 1})
            actual = []
            for op, depth, batch, read_first in cases:
                pipeline = [{'$replaceWith': {'v': {'a': '$v'}}} for _ in range(depth)]
                if read_first: pipeline += [{'$set': {'seen': field_expression('$getField', 'a')}}]
                expr = field_expression(op, 'a' if op == '$getField' else 'z', '$v', '$v')
                pipeline += [{'$project': {'_id': 0, 'r': expr}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
