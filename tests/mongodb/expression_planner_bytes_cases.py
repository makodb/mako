"""Planner BSON object/buffer limits and serialization order against MongoDB 8.0."""
import json
from pathlib import Path
from itertools import product
from bson import BSON, Decimal128, Int64
from expression_iteration_cases import observe
from expression_planner_cases import bindings, execute, forms, run
LIMITS = [16 * 1024 * 1024 + 16 * 1024, 125 * 1024 * 1024]

def _records(rows):
    return [(tuple(((key, value) for key, value in row.items() if key != 'result')), row['result']) for row in rows]

def _size_observations(db):
    results = []
    for limit, offset in product([16 * 1024 * 1024 + 16 * 1024, 125 * 1024 * 1024], [-128, -32, -16, -15, -14, -1, 0, 1]):
        target = limit + offset
        chunks = target // (1024 * 1024) - 1
        template = {'key': 0, 'payload': [''] * (chunks + 1)}
        tail = target - len(BSON.encode(template)) - chunks * 1024 * 1024
        bindings = {'chunk': 'x' * (1024 * 1024), 'tail': 'y' * tail, 'v': {'key': 0, 'payload': ['$$chunk'] * chunks + ['$$tail']}}
        expr = {'$isArray': {'$sortArray': {'input': ['$$v'], 'sortBy': 1}}}
        for mode in ['aggregate', 'projection', 'query', 'group', 'classic']:
            record = {'limit': limit, 'offset': offset, 'mode': mode, 'result': observe(db, expr, mode, let=bindings)}
            results.append(record)
    return _records(results)

def _order_observations(db):
    results = []
    for payload, depth, order, shape in product([0, 17, 126], [197, 198, 199, 200, 201], ['big_first', 'deep_first'], ['object', 'array', 'constants']):
        bindings = {'chunk': 'x' * (1024 * 1024), 'v0': 0}
        for i in range(1, depth + 1):
            bindings['v' + str(i)] = {'a': '$$v' + str(i - 1)}
        bindings['big'] = ['$$chunk'] * payload
        deep = '$$v' + str(depth)
        if shape == 'object':
            bindings['mixed'] = dict([('big', '$$big'), ('deep', deep)] if order == 'big_first' else [('deep', deep), ('big', '$$big')])
            inputs = ['$$mixed', '$_id']
        elif shape == 'array':
            bindings['mixed'] = ['$$big', deep] if order == 'big_first' else [deep, '$$big']
            inputs = ['$$mixed', '$_id']
        else:
            inputs = ['$$big', deep, '$_id'] if order == 'big_first' else [deep, '$$big', '$_id']
        expr = {'$isArray': {'$sortArray': {'input': inputs, 'sortBy': 1}}}
        for mode in ['aggregate', 'projection', 'query', 'group', 'classic']:
            result = observe(db, expr, mode, let=bindings)
            record = {'payload': payload, 'depth': depth, 'order': order, 'shape': shape, 'mode': mode, 'result': result}
            results.append(record)
    return _records(results)

def byte_bindings(target):
    chunks = target // (1024 * 1024) - 1
    template = {'key': 0, 'payload': [''] * (chunks + 1)}
    tail = target - len(BSON.encode(template)) - chunks * 1024 * 1024
    assert 0 <= tail < 2 * 1024 * 1024
    return {'chunk': 'x' * (1024 * 1024), 'tail': 'y' * tail, 'v': {'key': 0, 'payload': ['$$chunk'] * chunks + ['$$tail']}}

def byte_expressions():
    expressions = forms('$$v')
    for index, pattern in enumerate([1, Int64(1), 1.0, Decimal128('1'), {'key': 1}, {'key': 1.0, 'payload': Int64(-1)}]):
        expressions['sort' + str(index)] = {'$isArray': {'$sortArray': {'input': ['$$v', '$n'], 'sortBy': pattern}}}
    for operator in ['$and', '$or']:
        expressions[operator] = {'$isArray': {operator: [{'$eq': ['$$v', '$n']}, operator == '$and']}}
    expressions['object'] = {'$cond': [True, {'a': '$$v', 'b': '$n'}, 0]}
    return expressions

def _exact_observations(db):
    # Captured canonical overheads choose both sides of each byte boundary.
    # Every result is still compared against a live reference server.
    frames = json.loads(Path(__file__).with_name('expression_planner_byte_frames.json').read_text())
    expressions = byte_expressions()
    assert set(frames) == set(expressions)
    results = []
    for name, modes in frames.items():
        for limit, mode, offset in product(LIMITS, modes, [-1, 0, 1]):
            overhead, copies = modes[mode]
            target = (limit - overhead) // max(copies, 1) + offset
            result = observe(db, expressions[name], mode, 'empty', let=byte_bindings(target))
            results.append(((name, mode, limit, offset, target), result))
    return results

def measured(value):
    return {'$isArray': {'$sortArray': {'input': [value, '$n'], 'sortBy': 1}}}

def _projection_observations(db):
    results = []
    for payload, depth, order, shape in product([9, 17, 126], [190, 193, 194, 195], ['big_first', 'deep_first'], ['flat', 'nested', 'siblings']):
        variables = bindings(depth) | {'chunk': 'x' * (1024 * 1024), 'big': ['$$chunk'] * payload}
        fields = [('a', measured('$$big')), ('b', measured('$$v' + str(depth)))]
        if order == 'deep_first':
            fields.reverse()
        if shape == 'nested':
            fields = [('prefix.' + k, v) for k, v in fields]
        elif shape == 'siblings':
            fields = [(k + '.value', v) for k, v in fields]
        spec = dict(fields)
        for mode, collection in product(['aggregate', 'projection'], ['rows', 'empty', 'missing']):
            cmd = ({'aggregate': collection, 'pipeline': [{'$project': spec}], 'cursor': {'batchSize': 0}} if mode == 'aggregate' else {'find': collection, 'projection': spec, 'batchSize': 0}) | {'let': variables}
            results.append({'kind': 'mixed', 'payload': payload, 'depth': depth, 'order': order, 'shape': shape, 'mode': mode, 'collection': collection, 'result': execute(db, cmd)})
    for payload, copies, shape in product([6, 9, 17, 126], [1, 2, 3], ['flat', 'nested']):
        variables = {'chunk': 'x' * (1024 * 1024), 'big': ['$$chunk'] * payload}
        spec = {('prefix.' if shape == 'nested' else '') + str(index): measured('$$big') for index in range(copies)}
        for mode, collection in product(['aggregate', 'projection'], ['rows', 'empty', 'missing']):
            cmd = ({'aggregate': collection, 'pipeline': [{'$project': spec}], 'cursor': {'batchSize': 0}} if mode == 'aggregate' else {'find': collection, 'projection': spec, 'batchSize': 0}) | {'let': variables}
            results.append({'kind': 'copies', 'payload': payload, 'copies': copies, 'shape': shape, 'mode': mode, 'collection': collection, 'result': execute(db, cmd)})
    return _records(results)

def expression_planner_byte_size(addresses, client):
    return run(addresses, client, 'expression_planner_byte_size', _size_observations)

def expression_planner_byte_order(addresses, client):
    return run(addresses, client, 'expression_planner_byte_order', _order_observations)

def expression_planner_byte_exact(addresses, client):
    return run(addresses, client, 'expression_planner_byte_exact', _exact_observations)

def expression_planner_byte_projection(addresses, client):
    return run(addresses, client, 'expression_planner_byte_projection', _projection_observations)
