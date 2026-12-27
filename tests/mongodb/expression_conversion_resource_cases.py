"""Conversion allocation boundaries and deeply shared intermediate values."""
from itertools import product

from aggregate_cases import compare
from expression_conversion_cases import OPERATORS
from group_n_cases import traced


def expression_conversion_limits(addresses, client):
    cases = list(product(OPERATORS, [True, False], [-1, 0, 1], [True]))
    cases += list(product(OPERATORS, [True, False], [1], [False]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_conversion_limits
            connection.drop_database(db.name)
            actual = []
            for op, classic, offset, wrapped in cases:
                if op == '$objectToArray': base, per = (341, 285) if classic else (139, 106)
                else: base, per = (16541, 24) if classic else (98, 18)
                # Costs come from captured reference allocation fixtures. The
                # constructed input remains below the limit. A single-element
                # array charges the whole conversion result, with no BSON write.
                payload = (2**31 - 1 - base - 64) // 256 - per
                padding = 2**31 - 1 - base - 256 * (payload + per) + offset
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 0, 'v': 'x' * payload, 'pad': 'p' * padding})
                source = {f'f{i:03}': '$v' for i in range(256)} | {'pad': '$pad'}
                conversion = {'$objectToArray': [source]}
                if op == '$arrayToObject': conversion = {'$arrayToObject': [conversion]}
                expr = {'$isArray': {'$concatArrays': [[conversion]]} if wrapped else conversion}
                pipeline = ([{'$project': {'_id': 0, 'r': expr}}] if classic else
                            [{'$group': {'_id': None, 'r': {'$first': expr}}}])
                result = traced(db, pipeline)
                errors = [row for row in result if 'error' in row]
                assert bool(errors) == (wrapped and offset > 0), (op, classic, offset, wrapped, result)
                if errors: assert errors[0][2] == 146, errors
                actual.append(result)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_shared(addresses, client):
    cases = list(product(['object', 'array'], [5, 10, 20], OPERATORS, [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_conversion_shared
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x' * 1024})
            actual = []
            for kind, depth, op, bound in cases:
                pipeline = []; variables = {}
                if bound:
                    variables = {'x0': 'x' * 1024}
                    for i in range(depth):
                        value = '$$x'+str(i)
                        variables['x'+str(i+1)] = {'a': value, 'b': value} if kind == 'object' else [value, value]
                    value = '$$x'+str(depth)
                else:
                    value = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                    pipeline = [{'$replaceWith': {'v': value}} for _ in range(depth)]
                    value = '$v'
                conversion = ({op: [{'a': value, 'b': value}]} if op == '$objectToArray'
                              else {op: [[['a', value], ['b', value], ['a', value]]]})
                if op == '$arrayToObject': conversion = {'$objectToArray': [conversion]}
                pipeline += [{'$project': {'_id': 0, 'r': {'$size': conversion}}}]
                actual.append(traced(db, pipeline, **{'let': variables}))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_conversion_depth(addresses, client):
    cases = list(product(OPERATORS, [90, 97, 98, 99, 100, 101], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_conversion_depth
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 1})
            actual = []
            for op, depth, batch in cases:
                pipeline = [{'$replaceWith': {'v': {'a': '$v'}}} for _ in range(depth)]
                expr = {op: ['$v']} if op == '$objectToArray' else {op: [[['a', '$v']]]}
                pipeline += [{'$project': {'_id': 0, 'r': expr}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
