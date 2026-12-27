"""Planner BSON nesting and command-variable folding against MongoDB 8.0."""
from itertools import product
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from expression_iteration_cases import observe


def bindings(depth):
    values = {'v0': 0}
    for index in range(1, depth + 1):
        values['v' + str(index)] = {'a': '$$v' + str(index - 1)}
    return values


def execute(db, command):
    try:
        result = db.command(command)
        cursor = result.get('cursor', {})
        observation = {'ok': result['ok'], 'cursor': bool(cursor.get('id'))}
        if cursor.get('id'):
            db.command({'killCursors': command.get('find', command.get('aggregate')),
                        'cursors': [cursor['id']]})
        return observation
    except OperationFailure as error:
        return {'code': error.code, 'name': error.details.get('codeName')}


def run(addresses, client, name, observations):
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection[name]; connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'n': 1}); db.create_collection('empty')
            actual = observations(db)
            compare(actual, expected, [row[0] for row in actual])
            expected = actual
            connection.drop_database(db.name)
    return len(expected)


def forms(value):
    numeric={'$cond':['$n',1,value]}
    object_value={'$cond':['$n',{},value]}
    values=[value,'$n']
    expressions={
        'add':{'$add':[numeric,1]}, 'subtract':{'$subtract':[numeric,1]},
        'abs':{'$abs':numeric}, 'round':{'$round':[numeric,0]}, 'bitAnd':{'$bitAnd':[numeric,1]},
        'bsonSize':{'$bsonSize':object_value}, 'compare':{'$eq':['$n',value]},
        'minimum':{'$min':[value,'$n']}, 'average':{'$avg':[value,'$n']},
        'merge':{'$mergeObjects':[value,{'n':'$n'}]},
        'percentile':{'$percentile':{'input':values,'p':[0.5],'method':'approximate'}},
        'median':{'$median':{'input':values,'method':'approximate'}},
        'firstN':{'$firstN':{'input':values,'n':1}},
        'size':{'$size':[values]}, 'slice':{'$slice':[values,1]},
        'concat':{'$concatArrays':[[value],['$n']]}, 'reverse':{'$reverseArray':[values]},
        'range':{'$range':[0,numeric]}, 'union':{'$setUnion':[[value],['$n']]},
        'index':{'$indexOfArray':[values,'$n']}, 'truth':{'$allElementsTrue':[values]},
        'toObject':{'$arrayToObject':[[['a',value],['b','$n']]]},
        'getField':{'$getField':{'field':'a','input':value}},
        'setField':{'$setField':{'field':'a','input':value,'value':'$n'}},
        'zip':{'$zip':{'inputs':[['$n'],['$n']],'defaults':[value,0],'useLongestLength':True}},
        'map':{'$map':{'input':['$n'],'in':value}},
        'filter':{'$filter':{'input':values,'cond':True}},
        'reduce':{'$reduce':{'input':['$n'],'initialValue':value,'in':'$$value'}},
        'let_unused':{'$let':{'vars':{'x':value},'in':'$n'}},
        'let_used':{'$let':{'vars':{'x':value},'in':['$$x','$n']}},
    }
    return {name:{'$isArray':expression} for name,expression in expressions.items()}


def depth_observations(db, operators=False):
    results = []
    for depth in range(185 if operators else 190, 203):
        value = '$$v' + str(depth)
        base = {'$isArray': {'$sortArray': {'input': [value, '$_id'], 'sortBy': 1}}}
        expressions = forms(value) if operators else {
            'base': base, 'compare': {'$eq': [base, True]},
            'cond': {'$cond': ['$n', base, False]},
            'switch': {'$switch': {'branches': [{'case': '$n', 'then': base}], 'default': False}},
            'constant': {'$isArray': {'$sortArray': {'input': [value, value], 'sortBy': 1}}},
        }
        options = bindings(depth)
        for kind, mode, collection in product(expressions,
                ['aggregate', 'projection', 'query', 'group', 'classic'], ['rows', 'empty', 'missing']):
            key = (depth, kind, mode, collection)
            results.append((key, observe(db, expressions[kind], mode, collection, let=options)))
    return results


def expression_planner_depth(addresses, client):
    return run(addresses, client, 'expression_planner_depth', depth_observations)


def expression_planner_operators(addresses, client):
    return run(addresses, client, 'expression_planner_operators',
               lambda db: depth_observations(db, True))


def base_expression(depth):
    return {'$isArray': {'$sortArray': {'input': ['$$v' + str(depth), '$_id'], 'sortBy': 1}}}


def phase_observations(db):
    results = []
    for depth in [193, 194, 195, 199, 200, 201]:
        options = bindings(depth); expression = base_expression(depth)
        filters = [{}, {'_id': 0}, {'_id': 99}, {'_id': {'$in': []}}]
        for collection, path, index, mode, hint in product(
                ['rows', 'empty', 'missing'], ['r', 'a.b.r'], range(len(filters)),
                ['projection', 'query'], [None, '_id_', 'absent']):
            query = filters[index] if mode == 'projection' else filters[index] | {'$expr': expression}
            projection = {'_id': 0, path: expression} if mode == 'projection' else {'_id': 1}
            command = {'find': collection, 'filter': query, 'projection': projection,
                       'batchSize': 0, 'let': options}
            if hint is not None: command['hint'] = hint
            key = (depth, 'find', collection, path, index, mode, hint)
            results.append((key, execute(db, command)))
        prefixes = {'direct': [], 'sort': [{'$sort': {'_id': 1}}], 'limit': [{'$limit': 1}],
                    'skip': [{'$skip': 1}], 'set': [{'$set': {'z': 1}}],
                    'false': [{'$match': {'_id': {'$in': []}}}]}
        for collection, path, prefix, suffix in product(
                ['rows', 'empty', 'missing'], ['r', 'a.b.r'], prefixes, ['project', 'set', 'group']):
            stage = ({'$project': {'_id': 0, path: expression}} if suffix == 'project' else
                     {'$set': {path: expression}} if suffix == 'set' else
                     {'$group': {'_id': None, 'r': {'$first': expression}}})
            command = {'aggregate': collection, 'pipeline': prefixes[prefix] + [stage],
                       'cursor': {'batchSize': 0}, 'let': options}
            results.append(((depth, 'aggregate', collection, path, prefix, suffix), execute(db, command)))
    return results


def expression_planner_phase(addresses, client):
    return run(addresses, client, 'expression_planner_phase', phase_observations)


def queries_observations(db):
    results = []
    for depth in [191, 192, 193, 194, 195, 196, 199, 200, 201]:
        options = bindings(depth); expression = base_expression(depth)
        prefixes = {
            'direct': [], 'sort': [{'$sort': {'_id': 1}}], 'limit': [{'$limit': 1}],
            'skip': [{'$skip': 1}], 'set': [{'$set': {'z': 1}}],
            'set_id': [{'$set': {'_id': {'$add': ['$_id', 1]}}}],
            'replace': [{'$replaceWith': '$$ROOT'}], 'false': [{'$match': {'_id': {'$in': []}}}],
            'unwind': [{'$unwind': {'path': '$n', 'preserveNullAndEmptyArrays': True}}],
        }
        for collection, prefix, batch in product(['rows', 'empty', 'missing'], prefixes, [0, 101]):
            pipeline = prefixes[prefix] + [{'$match': {'$expr': expression}}, {'$project': {'_id': 1}}]
            command = {'aggregate': collection, 'pipeline': pipeline,
                       'cursor': {'batchSize': batch}, 'let': options}
            results.append(((depth, 'match', collection, prefix, batch), execute(db, command)))
        filters = [{'_id': 0}, {'_id': {'$eq': 0}}, {'_id': 99},
                   {'_id': {'$in': []}}, {'_id': {'$in': [0]}}]
        extras = [{}, {'skip': 1}, {'sort': {'_id': 1}}, {'sort': {'n': 1}}, {'hint': {'$natural': 1}}]
        for collection, path, index, extra in product(
                ['rows', 'empty', 'missing'], ['r', 'a.b.r'], range(len(filters)), extras):
            command = {'find': collection, 'filter': filters[index],
                       'projection': {'_id': 0, path: expression}, 'batchSize': 0, 'let': options} | extra
            results.append(((depth, 'find', collection, path, index, extra), execute(db, command)))
    return results


def expression_planner_queries(addresses, client):
    return run(addresses, client, 'expression_planner_queries', queries_observations)


def precedence_observations(db):
    results = []
    for depth in [198, 199, 200, 201]:
        options = bindings(depth); expression = base_expression(depth)
        for collection, location, n, batch in product(
                ['rows', 'empty', 'missing'], ['key', 'first', 'last', 'pair_before', 'pair_after'],
                [0, 'bad', 1], [0, 101]):
            ordinary = {'_id': None, 'r': {'$firstN': {'input': '$n', 'n': n}}}
            deep = {'_id': None, 'deep': {'$first': expression}}
            if location.startswith('pair_'):
                groups = [ordinary, deep] if location == 'pair_before' else [deep, ordinary]
            elif location == 'key': groups = [ordinary | {'_id': expression}]
            elif location == 'first': groups = [deep | {'r': ordinary['r']}]
            else: groups = [ordinary | {'deep': deep['deep']}]
            command = {'aggregate': collection, 'pipeline': [{'$group': group} for group in groups],
                       'cursor': {'batchSize': batch}, 'let': options}
            results.append(((depth, collection, location, n, batch), execute(db, command)))
    return results


def expression_planner_precedence(addresses, client):
    return run(addresses, client, 'expression_planner_precedence', precedence_observations)
