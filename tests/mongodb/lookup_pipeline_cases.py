"""Correlated and uncorrelated foreign pipelines, including empty outer inputs."""
from itertools import product


def setup(db):
    db.rows.insert_many([{'_id': 0, 'key': 1, 'keys': [1, 2]},
                         {'_id': 1, 'key': 2, 'keys': []},
                         {'_id': 2, 'key': None}, {'_id': 3}])
    foreign = [{'_id': 10, 'key': 1, 'n': 4}, {'_id': 11, 'key': 1, 'n': 2},
               {'_id': 12, 'key': 2, 'n': 8}, {'_id': 13, 'n': 1},
               {'_id': 14, 'key': None, 'n': 3}]
    db.foreign.insert_many(foreign); db.indexed.insert_many(foreign)
    db.indexed.create_index('key', name='join_key'); db.create_collection('empty')


def requests():
    eq = {'$match': {'$expr': {'$eq': ['$key', '$$x']}}}
    base = {'from': 'foreign', 'let': {'x': '$key'}, 'pipeline': [eq, {'$sort': {'_id': 1}}], 'as': 'joined'}
    specs = [('binding', base), ('all', {**base, 'let': {}, 'pipeline': [{'$sort': {'_id': 1}}]}),
             ('equality_and_pipeline', {**base, 'localField': 'key', 'foreignField': 'key'}),
             ('missing_binding', {**base, 'let': {'x': '$missing'}}),
             ('root_binding', {**base, 'let': {'x': '$$ROOT.key'}}),
             ('nested', {**base, 'pipeline': [eq, {'$lookup': {'from': 'indexed', 'let': {'outer': '$$x'},
                 'pipeline': [{'$match': {'$expr': {'$eq': ['$key', '$$outer']}}}, {'$sort': {'_id': 1}}],
                 'as': 'inner'}}, {'$sort': {'_id': 1}}]}),
             ('shadow', {**base, 'pipeline': [{'$lookup': {'from': 'indexed', 'let': {'x': '$n'},
                 'pipeline': [{'$project': {'_id': 1, 'bound': '$$x'}}, {'$sort': {'_id': 1}}], 'as': 'inner'}},
                 {'$sort': {'_id': 1}}]}),
             ('documents', {'let': {'x': '$key'}, 'pipeline': [{'$documents': [{'_id': 1, 'key': 1}, {'_id': 2, 'key': 2}]}, eq], 'as': 'joined'}),
             ('documents_bound', {'let': {'x': '$key'}, 'pipeline': [{'$documents': [{'value': '$$x'}]}], 'as': 'joined'}),
             ('documents_nested', {'pipeline': [{'$documents': [{'key': 1}]}, {'$lookup': {
                 'from': 'indexed', 'localField': 'key', 'foreignField': 'key', 'pipeline': [{'$sort': {'_id': 1}}], 'as': 'nested'}}], 'as': 'joined'})]
    for label, pipeline in [
        ('sort_limit', [eq, {'$sort': {'n': -1}}, {'$limit': 1}]),
        ('count', [eq, {'$count': 'total'}]),
        ('group', [eq, {'$group': {'_id': '$key', 'total': {'$sum': '$n'}}}]),
        ('sort_group', [eq, {'$sort': {'n': 1}}, {'$group': {'_id': '$key', 'first': {'$first': '$n'}}}]),
        ('project_binding', [{'$project': {'_id': 1, 'bound': '$$x'}}, {'$sort': {'_id': 1}}]),
        ('undefined', [{'$project': {'value': '$$missing'}}]),
        ('constant_error', [{'$project': {'value': {'$divide': [1, 0]}}}]),
        ('bound_error', [{'$project': {'value': {'$divide': [1, '$$x']}}}]),
        ('bound_size', [{'$project': {'value': {'$size': '$$x'}}}]),
        ('missing_expression', [{'$project': {'value': {'$missing': 1}}}]),
    ]: specs.append((label, {**base, 'pipeline': pipeline}))
    for name in ['', 'x', 'x_y', 'X', 'CURRENT', 'ROOT', 'NOW', 'x.y', '$x']:
        specs.append(('name-' + name, {**base, 'let': {name: '$key'}, 'pipeline': []}))
    for label, variables in [('siblings', {'x': '$key', 'y': '$$x'}),
                             ('zero', {'x': 0}), ('array', {'x': '$keys'}),
                             ('constant_error', {'x': {'$divide': [1, 0]}}),
                             ('undefined', {'x': '$$missing'})]:
        specs.append(('let-' + label, {**base, 'let': variables}))
    for field in ['localField', 'foreignField']:
        specs.append(('one-' + field, {**base, field: 'key'}))
    for label, specification in specs:
        for collection, batch, indexed in product(['rows', 'empty', 'missing'], [0, 1, 101], [False, True]):
            spec = {**specification}
            if indexed and 'from' in spec: spec['from'] = 'indexed'
            yield [label, collection, batch, indexed], {'aggregate': collection,
                'pipeline': [{'$sort': {'_id': 1}}, {'$lookup': spec}], 'cursor': {'batchSize': batch}}
    for prefix, suffix, batch in product([
            [{'$group': {'_id': '$key'}}], [{'$count': 'key'}],
            [{'$sort': {'key': 1, '_id': 1}}], [{'$unwind': '$keys'}],
            [{'$project': {'key': 1}}]], [[], [{'$count': 'n'}], [{'$unwind': '$joined'}]], [0, 1, 101]):
        yield ['composition', repr(prefix), repr(suffix), batch], {'aggregate': 'rows',
            'pipeline': [*prefix, {'$lookup': base}, *suffix, {'$sort': {'_id': 1}}], 'cursor': {'batchSize': batch}}
