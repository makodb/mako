"""Object merging preserves BSON order, overwrites, array boundaries and error timing."""
from itertools import product

from bson import BSON, Binary, Code, Decimal128, Int64, MaxKey, MinKey, ObjectId, Regex, Timestamp
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_accumulator_cases import ordered_expression
from expression_quantile_cases import read_expression
from group_bson_cases import raw_grouped
from group_n_cases import traced


def merge(operand):
    return {'$mergeObjects': operand}


def expression_merge_parser(addresses, client):
    operands = [None, True, 0, 1.5, 'x', [], [1], [1, 2], {}, {'x': 1},
                '$v', '$missing', '$$REMOVE', '$$UNKNOWN', '$', '$$SEARCH_META',
                {'$literal': [{'a': 1}, {'a': 2}]}, {'$size': 1}, {'$bad': 1},
                [1, {'$size': 1}], [{'$bad': 1}, {'$size': 1}],
                [{'$size': 1}, {'$bad': 1}], {'a.b': 1}, {'$literal': {'$x': 1}}]
    cases = list(product(operands, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_merge_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [{'a': 1}, {'b': 2}]}); db.create_collection('empty')
            actual = [read_expression(db, merge(operand), mode, collection, batch)
                      for operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_values(addresses, client):
    atoms = [None, 0, Int64(1), 1., -0., Decimal128('1.00'), float('nan'),
             'x', [], [1, None], {'n': 1}, {'n': None}, Binary(b'abc', 0),
             ObjectId('0123456789abcdef01234567'), Timestamp(1, 2),
             Regex('a', 'i'), MinKey(), MaxKey(), Code('x'), Code('x', {'a': 1})]
    documents = [{}, {'z': 1, 'a': 2}, {'a': 3, 'z': 4}, {'nested': {'a': 1}},
                 {'nested': {'b': 2}}, {'': 1}, {'a.b': 3}, {'$x': 4}]
    documents += [{'a': atom, 'z': atom} for atom in atoms]
    rows = []
    for left, right in product(documents, documents):
        rows.append({'_id': len(rows), 'a': left, 'b': right, 'v': [left, None, right]})
    rows += [{'_id': len(rows), 'a': None, 'v': []}, {'_id': len(rows)+1}]
    operands = ['$v', ['$v'], ['$a', '$b'], ['$b', '$a'],
                ['$a', '$missing', '$b'], [merge('$v'), '$a'],
                [{'a': '$missing'}, '$a', {'z': '$$REMOVE'}]]
    cases = list(product(operands, ['aggregate', 'projection']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_values
            connection.drop_database(db.name); db.rows.insert_many(rows)
            actual = [ordered_expression(db, merge(operand), mode, 37) for operand, mode in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(rows) * len(cases)


def expression_merge_evaluation(addresses, client):
    operands = ['$v', ['$v'], ['$v', None], [None, '$v'],
                [None, '$v', None], ['$v', 0, None], [0, None, '$v'], [0, '$v', None],
                [{'$literal': [{'a': 1}]}, '$v'],
                [merge(['$v', 0]), None], [merge([0, None]), '$v'],
                [merge('$v'), {'a': 4}], ['$v', {'$size': '$v'}],
                [{'$size': '$v'}, '$v'], ['$v', {'$size': None}],
                [{'a': '$missing'}, '$v', {'a': '$$REMOVE'}]]
    expressions = []
    for operand in operands:
        value = merge(operand)
        expressions += [value, {'$cond': [True, 1, value]}, {'$ifNull': [1, value]},
                        {'$and': [False, value]}]
    cases = list(product(expressions, ['project', 'key', 'accumulator', 'prefix'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': 0, 'v': {'a': 1}, 's': 1e16},
                                 {'_id': 1, 'v': [{'a': 3}, {'a': 4}], 's': 1},
                                 {'_id': 2, 'v': 1, 's': -1e16}])
            db.create_collection('empty')
            actual = []
            for expr, mode, collection, batch in cases:
                if mode == 'project': pipeline = [{'$project': {'r': expr}}]
                elif mode == 'key': pipeline = [{'$group': {'_id': expr, 's': {'$sum': '$s'}}}, {'$sort': {'_id': 1}}]
                elif mode == 'accumulator': pipeline = [{'$group': {'_id': None, 'r': {'$first': expr}, 's': {'$sum': '$s'}}}]
                else: pipeline = [{'$set': {'r': expr}}, {'$group': {'_id': None, 's': {'$sum': '$s'}}}]
                actual.append(traced(db, pipeline, collection, batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_updates(addresses, client):
    expressions = [merge(operand) for operand in ['$v', ['$a', '$b'], '$missing', '$$REMOVE',
                   {'$literal': [{'a': 1}, {'a': 2}]}, {'$size': '$v'}, {'$size': 1},
                   [{'_id': '$_id', 'default': 1}, '$$ROOT'], [0, '$v', None]]]
    cases = list(product(expressions, [False, True], ['$set', '$replaceWith']))
    rows = [{'_id': 0, 'v': [{'x': 1}, {'x': 2}], 'a': {'a': 1}, 'b': {'b': 2}},
            {'_id': 1, 'v': 1}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi, stage in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                pipeline = [{stage: {'r': expr} if stage == '$set' else expr}]
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': pipeline, 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': pipeline}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_composition(addresses, client):
    prefixes = [[], [{'$set': {'x': '$v'}}], [{'$project': {'x': '$v', 'v': 1}}],
                [{'$replaceWith': {'_id': '$_id', 'x': '$v', 'v': '$v'}}],
                [{'$unset': 'v'}], [{'$unwind': {'path': '$v', 'preserveNullAndEmptyArrays': True}}]]
    cases = list(product(prefixes, ['$v', '$x', ['$x'], [merge('$x'), merge('$v')]], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_merge_composition
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value, 'x': {'old': 1}} for i, value in
                                 enumerate([[{'a': 1}, {'b': 2}], [], {'a': 3}, None])])
            actual = []
            for prefix, operand, batch in cases:
                expr = merge(operand)
                pipeline = prefix + [{'$match': {'$expr': {'$ne': [expr, {}]}}},
                                     {'$project': {'_id': 1, 'r': expr}}, {'$sort': {'_id': 1}}]
                actual.append(traced(db, pipeline, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_bson(addresses, client):
    source = BSON.encode({'_id': 0, 'a': {'a': None, 'b': 'x'}, 'b': {'a': 'y', 'c': None},
                          'v': [None, {'a': None}, {'b': 'x'}]})
    source = source.replace(b'\x0aa\0', b'\x06a\0').replace(b'\x02b\0', b'\x0eb\0')
    source = source.replace(b'\x0a0\0', b'\x060\0')
    cases = [['$a', '$b'], ['$b', '$a'], '$v', ['$v'], ['$v', None],
             ['$a', {'a': '$missing'}], ['$a', {'a': '$$REMOVE'}]]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_bson
            connection.drop_database(db.name); db.rows.insert_one(RawBSONDocument(source))
            actual = [raw_grouped(db, [{'$project': {'r': merge(value)}}], None) for value in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_variables(addresses, client):
    cases = [(merge('$$xs'), {'xs': [{'a': 1}, {'a': 2}]}),
             ('$$r', {'xs': [{'a': 1}, {'b': 2}], 'r': merge('$$xs')}),
             ('$$r', {'r': merge([{'a': 1}, {'a': 2}])}),
             ('$$r', {'r': merge([{'a': 1}, '$v'])}),
             (merge(['$$xs', '$v']), {'xs': {'a': 0}})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_variables
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': {'a': i}} for i in range(3)])
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_merge_memory(addresses, client):
    # Shared intermediate fields may exceed BSON's output limit and 100 MiB.
    # An overwrite removes their payload before final serialization.
    cases = list(product([1, 2, 12, 13], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_merge_memory
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'blob': 'x'*(8*1024*1024)})
            actual = []
            for count, overwrite, scalar in cases:
                operands = [{f'f{i}': '$blob'} for i in range(count)]
                if overwrite: operands += [{f'f{i}': i for i in range(count)}]
                expression = merge(operands)
                if scalar: expression = {'$type': expression}
                actual.append(traced(db, [{'$project': {'_id': 0, 'r': expression}}]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
