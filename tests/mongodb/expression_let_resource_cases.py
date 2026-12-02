"""Lexical binding allocation boundaries and shared intermediate values."""
from itertools import product

from aggregate_cases import compare
from expression_conversion_cases import OPERATORS
from expression_let_cases import local
from group_n_cases import traced


def expression_let_limits(addresses, client):
    cases = list(product(OPERATORS, [True, False], [-1, 0, 1], [True]))
    cases += list(product(OPERATORS, [True, False], [1], [False]))
    cases = [(op, classic, offset, wrapped, nested) for op, classic, offset, wrapped in cases for nested in [False, True]]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_let_limits
            connection.drop_database(db.name)
            actual = []
            for op, classic, offset, wrapped, nested in cases:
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
                conversion = local({'x': conversion}, local({'x': '$$x'}, '$$x') if nested else '$$x')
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


def expression_let_shared(addresses, client):
    cases = list(product(['object', 'array'], [5, 10, 20], ['expression', 'pipeline'], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_let_shared
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': 'x'*1024})
            actual = []
            for kind, depth, source, group in cases:
                pipeline = []; value = '$v'
                if source == 'pipeline':
                    repeated = {'a': '$v', 'b': '$v'} if kind == 'object' else ['$v', '$v']
                    pipeline = [{'$replaceWith': {'v': repeated}} for _ in range(depth)]
                    value = local({'x': '$v'}, '$$x')
                else:
                    repeated = {'a': '$$x', 'b': '$$x'} if kind == 'object' else ['$$x', '$$x']
                    for _ in range(depth): value = local({'x': value}, repeated)
                checked = {'$isArray': value}
                pipeline += ([{'$group': {'_id': None, 'r': {'$first': checked}}}] if group else [{'$project': {'_id': 0, 'r': checked}}])
                actual.append(traced(db, pipeline))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_let_depth(addresses, client):
    cases = list(product(['$$x', '$$x.a', ['$$x']], [90, 97, 98, 99, 100, 101], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_let_depth
            connection.drop_database(db.name); db.rows.insert_one({'_id': 0, 'v': {'a': 1}})
            actual = []
            for body, depth, batch in cases:
                pipeline = [{'$replaceWith': {'v': {'a': '$v'}}} for _ in range(depth)]
                pipeline += [{'$project': {'_id': 0, 'r': local({'x': '$v'}, body)}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
