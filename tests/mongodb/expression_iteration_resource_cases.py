"""Per-iteration memory limits and periodic reduction depth checks."""
from itertools import product
from aggregate_cases import compare
from expression_iteration_cases import iteration
from group_n_cases import traced

LIMIT = 100 * 1024 * 1024


def expression_iteration_memory(addresses, client):
    cases = list(product(['$map', '$reduce', '$filter'], [-1, 0, 1], [False, True], [False, True]))
    cases += [('$reduce_empty', offset, group, False) for offset, group in product([0, 1], [False, True])]
    cases += [('$reduce_early', offset, group, False) for offset, group in product([0, 1], [False, True])]
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_iteration_memory; connection.drop_database(db.name)
            actual = []
            for op, offset, group, disk in cases:
                # Classic strings cost payload+40 bytes. Map counts each mapped
                # value; reduce counts its entire array, including the 56-byte
                # header. Filter has no analogous 100 MiB result counter.
                base = 0 if op == '$map' else 56
                length = (LIMIT-base)//128-40
                extra = LIMIT-base-128*(length+40)+offset
                db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'x'*length, 'pad': 'p'*(length+extra)})
                array = ['$v']*127+['$pad']
                if op == '$map':
                    expr = iteration(op, {'$range': [0, 128]}, {'$cond': [{'$eq': ['$$x', 127]}, '$pad', '$v']})
                elif op == '$filter': expr = iteration(op, array, True)
                elif op == '$reduce_empty': expr = iteration('$reduce', [], 1, initialValue=array)
                elif op == '$reduce_early': expr = iteration('$reduce', [0, 1], {'$cond': [{'$eq': ['$$this', 0]}, array, 1]})
                else: expr = iteration(op, [1], array)
                expression = {'$isArray': expr}
                pipeline = ([{'$group': {'_id': None, 'r': {'$first': expression}}}] if group else
                            [{'$project': {'_id': 0, 'r': expression}}])
                trace = traced(db, pipeline, allowDiskUse=disk)
                errors = [row for row in trace if 'error' in row]
                assert bool(errors) == (offset > 0 and op in ['$map', '$reduce', '$reduce_early']), (op, offset, group, disk, trace)
                if errors: assert errors[0][2] == 146, errors
                actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_iteration_depth(addresses, client):
    cases = list(product(['object', 'array'], [0, 1, 15, 16, 17, 399, 400, 401], [False, True], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_iteration_depth; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0})
            actual = []
            for kind, count, group, batch in cases:
                body = {'a': '$$value'} if kind == 'object' else ['$$value']
                expression = {'$isArray': iteration('$reduce', {'$range': [0, count]}, body)}
                pipeline = ([{'$group': {'_id': None, 'r': {'$first': expression}}}] if group else
                            [{'$project': {'_id': 0, 'r': expression}}])
                trace = traced(db, pipeline, batch=batch)
                errors = [row for row in trace if 'error' in row]
                assert bool(errors) == (count == 401), (kind, count, group, batch, trace)
                if errors: assert errors[0][2] == 15, errors
                actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_iteration_depth_backoff(addresses, client):
    cases = list(product(['object', 'array'], [399, 400], [0, 1, 128, 129], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_iteration_depth_backoff; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': 1})
            actual = []
            for kind, depth, count, batch in cases:
                wrapped = {'a': '$v'} if kind == 'object' else ['$v']
                pipeline = [{'$replaceWith': {'v': wrapped}} for _ in range(depth)]
                body = {'$cond': [{'$lt': ['$$this', 100]}, [], '$v']}
                expression = {'$isArray': iteration('$reduce', {'$range': [0, count]}, body, initialValue='$v')}
                pipeline += [{'$project': {'_id': 0, 'r': expression}}]
                trace = traced(db, pipeline, batch=batch)
                errors = [row for row in trace if 'error' in row]
                assert bool(errors) == (depth == 400 and count == 129), (kind, depth, count, batch, trace)
                if errors: assert errors[0][2] == 15, errors
                actual.append(trace)
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)
