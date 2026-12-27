"""Randomness across lookup replay, cache prefixes, views and cursor mutations."""
from copy import deepcopy
from itertools import product
import math
from bson import BSON
from bulk_write_cases import raw_command

def observe(rows, reference):
    pass

def specs():
    random = {'$rand': {}}
    project = {'$project': {'_id': 1, 'key': 1, 'r': random}}
    sort = {'$sort': {'_id': 1}}
    match = {'$match': {'$expr': {'$lt': [random, 1]}}}
    dead = {'$project': {'_id': 1, 'key': 1, 'd': {'$cond': [True, 42, random]}}}
    nested = {'$lookup': {'from': 'foreign', 'pipeline': [project], 'as': 'nested'}}
    modes = {
        'project': [project],
        'set': [{'$set': {'r': random}}],
        'sort_project': [sort, project],
        'limit_project': [sort, {'$limit': 2}, project],
        'filter_project': [{'$match': {'key': 1}}, project],
        'computed_prefix': [{'$set': {'extra': 42}}, project],
        'match': [match],
        'sort_match': [sort, match],
        'set_match': [{'$set': {'extra': 42}}, match],
        'project_match': [{'$project': {'_id': 1, 'key': 1}}, match],
        'split_match': [{'$set': {'extra': 42}}, {'$match': {'extra': 42, 'key': 1, '$expr': {'$lt': [random, 1]}}}],
        'dead': [dead],
        'sort_dead': [sort, dead],
        'dead_match': [{'$match': {'$expr': {'$cond': [True, True, random]}}}],
        'group_samples': [{'$group': {'_id': '$key', 'r': {'$push': random}}}, sort],
        'group_project': [{'$group': {'_id': '$key', 'n': {'$sum': 1}}}, project, sort],
        'facet': [{'$facet': {'values': [project]}}],
        'nested': [nested],
        'sort_nested': [sort, nested],
        'let_sample': [{'$project': {'_id': 1, 'r': {'$let': {'vars': {'sample': random}, 'in': ['$$sample', '$$sample']}}}}],
        'map_samples': [{'$project': {'_id': 1, 'r': {'$map': {'input': [0, 1, 2], 'in': random}}}}],
        'documents': [{'$documents': [{'_id': 10, 'r': random}]}],
        'documents_dead': [{'$documents': [{'_id': 10, 'd': {'$cond': [True, 42, random]}}]}],
    }
    for name, pipeline in modes.items():
        spec = {'as': 'joined', 'pipeline': pipeline}
        if not name.startswith('documents'):
            spec['from'] = 'foreign'
        yield name, spec, []
    for name, pipeline in [('view_project', [project]), ('view_match', [match]), ('view_dead', [dead]), ('view_sort_project', [sort, project])]:
        yield name, {'from': 'random_view', 'as': 'joined', 'pipeline': []}, pipeline

def scenarios():
    yield from product(specs(), [False, True], [0, 3], ['none', 'insert', 'update', 'drop'], [0, 1])

def capture(address, client, rows=None):
    if rows is None:
        rows = []
    with client(address) as connection:
        db = connection.random_lookup_probe
        for (name, template, view), bound, count, action, first in scenarios():
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'key': 1} for i in range(16)])
            db.create_collection('foreign')
            if count:
                db.foreign.insert_many([{'_id': 10 + i, 'key': 1 if i < 2 else 2} for i in range(count)])
            row = {'case': [name, bound, count, action, first], 'requests': [], 'replies': [], 'trace': []}
            rows.append(row)
            if view:
                setup = {'create': 'random_view', 'viewOn': 'foreign', 'pipeline': view}
                reply = raw_command(address, db.name, setup)
                row['view_setup'] = {'request': BSON.encode(setup).hex(), 'reply': reply.raw.hex()}
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    row['trace'].append(['error', body])
                    continue
            spec = deepcopy(template)
            if bound:
                spec['let'] = {'unused': '$_id'}
            command = {'aggregate': 'rows', 'pipeline': [{'$sort': {'_id': 1}}, {'$lookup': spec}], 'cursor': {'batchSize': first}}
            cursor_id = None
            for step in range(64):
                row['requests'].append(BSON.encode(command).hex())
                reply = raw_command(address, db.name, command)
                row['replies'].append(reply.raw.hex())
                body = BSON(reply.raw).decode()
                if not body['ok']:
                    if body['code'] == 43:
                        assert cursor_id is not None and body['errmsg'] == f'cursor id {cursor_id} not found'
                        body['errmsg'] = 'cursor id <CURSOR_ID> not found'
                    row['trace'].append(['error', body])
                    break
                cursor = body['cursor']
                cursor_id = cursor['id']
                collection = cursor['ns'].split('.', 1)[1]
                row['trace'].append([bool(cursor_id), cursor['ns'], [BSON.encode(doc).hex() for doc in cursor.get('firstBatch', cursor.get('nextBatch'))]])
                if step == 0:
                    if action == 'insert':
                        db.foreign.insert_one({'_id': 20, 'key': 1})
                    elif action == 'update':
                        db.foreign.update_many({}, {'$set': {'key': 3}})
                    elif action == 'drop':
                        db.foreign.drop()
                if not cursor_id:
                    break
                command = {'getMore': cursor_id, 'collection': collection, 'batchSize': 1}
            else:
                raise AssertionError(('cursor did not exhaust', row['case']))
        connection.drop_database(db.name)
    return rows

def normalized(rows):
    results = []
    for row in rows:
        samples = {}
        def normalize(value, path=(), random=False):
            if isinstance(value, dict):
                return {key: normalize(child, path + (key,), random or key == 'r') for key, child in value.items()}
            if isinstance(value, list):
                return [normalize(child, path + (index,), random) for index, child in enumerate(value)]
            if not random:
                return value
            assert type(value) is float and math.isfinite(value) and 0 <= value < 1, ('invalid sample', row['case'], value)
            # Preserve equality/reuse across outer rows without comparing RNG output.
            # Some reference stages, including facets, can cache these samples.
            identities = samples.setdefault(path, {})
            identity = identities.setdefault(value, len(identities))
            return f'<random-double:{identity}>'
        trace = []
        for part in row['trace']:
            if part[0] == 'error':
                trace.append(part)
                continue
            documents = []
            for raw in part[2]:
                doc = BSON(bytes.fromhex(raw)).decode()
                if row['case'][0] == 'let_sample':
                    for joined in doc['joined']:
                        assert joined['r'][0] == joined['r'][1], ('variable not reused', row['case'])
                documents.append(BSON.encode(normalize(doc)).hex())
            trace.append([part[0], part[1], documents])
        results.append(trace)
    return results

def random_lookups(addresses, client):
    expected = None
    for address in reversed(addresses):
        rows = capture(address, client)
        observe(rows, expected is None)
        actual = normalized(rows)
        if expected is not None:
            differences = [row['case'] for row, a, e in zip(rows, actual, expected, strict=True) if a != e]
            assert not differences, (len(differences), differences[:20])
        expected = actual
    return len(expected)
