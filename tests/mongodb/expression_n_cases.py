"""N array expressions: validation, bounded selection and deferred evaluation."""
from itertools import permutations, product

from bson import BSON, Decimal128, Int64
from bson.raw_bson import RawBSONDocument
from pymongo.server_api import ServerApi

from aggregate_cases import compare
from expression_quantile_cases import read_expression
from expression_accumulator_cases import ordered_expression
from group_n_cases import initializer_values, traced
from group_cases import numeric_inputs
from group_minmax_cases import tie_sequences
from group_bson_cases import raw_grouped

OPERATORS = ['$firstN', '$lastN', '$minN', '$maxN']


def reduction(op, n=2, value='$v'):
    return {op: {'n': n, 'input': value}}


def expression_n_parser(addresses, client):
    operands = [None, True, 1, 'x', [], [1], {}, {'n': 1}, {'input': '$v'},
                {'n': 1, 'input': '$v'}, {'n': 1, 'input': []}, {'n': '$$UNKNOWN', 'input': '$v'},
                {'n': 1, 'input': '$$UNKNOWN'}, {'n': 1, 'input': '$$SEARCH_META'},
                {'n': 0, 'input': {'$size': 1}}, {'n': {'$size': 1}, 'input': '$v'},
                {'n': 1, 'input': {'$bad': 1}}]
    fields = {'n': {'$bad': 1}, 'input': {'$bad': 2}, 'unknown': 1}
    operands += [{key: fields[key] for key in order} for order in permutations(fields)]
    cases = list(product(OPERATORS, operands, ['aggregate', 'projection', 'query'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address, server_api=ServerApi('1', strict=True)) as connection:
            db = connection.expression_n_parser
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [3, 1, 2]}); db.create_collection('empty')
            actual = [read_expression(db, {op: operand}, mode, collection, batch)
                      for op, operand, mode, collection, batch in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_bounds(addresses, client):
    cases = list(product(OPERATORS, initializer_values(), [False, True],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_bounds
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'v': [3, None, 1, 2]}); db.create_collection('empty')
            actual = []
            for op, n, dynamic, collection, batch in cases:
                if dynamic: db.rows.update_one({'_id': 0}, {'$set': {'n': n}})
                actual.append(read_expression(db, reduction(op, '$n' if dynamic else {'$literal': n}),
                                              collection=collection, batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_values(addresses, client):
    sequences = numeric_inputs()+list(tie_sequences())
    sequences += [[{'a': 1}, [2], None, {'b': [3]}, []], [None, None, None]]
    cases = list(product(OPERATORS, [1, 2, 3, 8, 16, 17, 33, 100, Int64(2**63-1)],
                         ['aggregate', 'projection']))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_values
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(sequences)])
            actual = [ordered_expression(db, reduction(op, n), mode, batch=23) for op, n, mode in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)*len(sequences)


def expression_n_evaluation(addresses, client):
    pairs = [(2, '$v'), (0, {'$size': 1}), (1, {'$size': 1}), ({'$size': 1}, []),
             ({'$size': '$v'}, '$v'), ({'$size': '$v'}, {'$arrayElemAt': [1, 0]})]
    expressions = []
    for op, (n, value) in product(OPERATORS, pairs):
        expr = reduction(op, n, value)
        expressions += [expr, {'$cond': [True, 1, expr]}, {'$ifNull': [1, expr]}, {'$and': [False, expr]}]
    cases = list(product(expressions, ['project', 'key', 'accumulator', 'prefix'],
                         ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_evaluation
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': v, 's': total} for i, (v, total) in
                                 enumerate([([1, 2], 1e16), (3, 1), (None, -1e16)])])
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


def expression_n_updates(addresses, client):
    expressions = [reduction(op, n, value) for op, (n, value) in product(OPERATORS,
        [(2, '$v'), ('$n', '$v'), (2, ['$a', '$b']), (1, '$missing'), (0, '$v'),
         ({'$size': '$v'}, '$v'), ({'$size': 1}, '$v'), (2, {'$size': '$v'})])]
    cases = list(product(expressions, [False, True]))
    rows = [{'_id': 0, 'v': [3, 1, 5], 'n': 1, 'a': 4, 'b': 8}, {'_id': 1, 'v': 1, 'n': 2}, {'_id': 2}]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_updates
            connection.drop_database(db.name)
            actual = []
            for expr, multi in cases:
                db.rows.delete_many({}); db.rows.insert_many(rows)
                reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}], 'multi': multi}]})
                result = {**{key: reply[key] for key in ['n', 'nModified']},
                          'errors': [(e['index'], e['code']) for e in reply.get('writeErrors', [])]}
                reply = db.command({'update': 'missing', 'updates': [{'q': {}, 'u': [{'$set': {'r': expr}}]}]})
                result['parseErrors'] = [(e['index'], e['code']) for e in reply.get('writeErrors', [])]
                actual.append((result, [BSON.encode(row).hex() for row in db.rows.find({}).sort('_id')]))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_renames(addresses, client):
    prefixes = [[{'$set': {'x': '$v', 'n': '$count'}}], [{'$project': {'x': '$v', 'n': '$count'}}],
                [{'$set': {'y': '$v', 'm': '$count'}}, {'$set': {'x': '$y', 'n': '$m'}}]]
    cases = list(product(OPERATORS, prefixes, ['$x', {'$ifNull': ['$x', []]}],
                         ['$n', {'$ifNull': ['$n', 1]}], [0, 1, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_renames
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': v, 'count': count, 'x': x, 'n': n} for i, (v, count, x, n) in enumerate([
                ([1, 2], 1, [9], 1), ([9], 1, [1, 2], 1), ([1, 2], 1, [1, 2], 2),
                ([1, 2], 2, [1, 2], 1), ([1, 2], 1, [1, 2], 0)])])
            actual = []
            for op, prefix, value, n, batch in cases:
                expr = reduction(op, n, value)
                actual.append(traced(db, prefix + [{'$match': {'$expr': {'$eq': [expr, [1]]}}},
                    {'$project': {'r': expr}}, {'$sort': {'_id': 1}}], batch=batch))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_variables(addresses, client):
    cases = []
    for op in OPERATORS:
        cases += [(reduction(op, '$$n', '$$xs'), {'n': 2, 'xs': [3, 1, 2]}),
                  ('$$r', {'r': reduction(op, 1, [3, 1, 2])}),
                  ('$$r', {'r': reduction(op, 0, [3, 1, 2])}),
                  ('$$r', {'r': reduction(op, 1, '$v')}),
                  ({'$percentile': {'input': '$v', 'p': reduction(op, 1, [0, 1]), 'method': 'approximate'}}, {})]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_variables
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': [i, i+1]} for i in range(3)])
            actual = [read_expression(db, expr, batch=1, **{'let': variables}) for expr, variables in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_bson(addresses, client):
    source = BSON.encode({'_id': 0, 'v': [None, 'x', None, {'a': 'x'}, [], 1]})
    source = source.replace(b'\x0a0\0', b'\x060\0').replace(b'\x021\0', b'\x0e1\0').replace(b'\x02a\0', b'\x0ea\0')
    cases = list(product(OPERATORS, [1, 3, 100], ['$v', ['$v', '$missing']]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_bson
            connection.drop_database(db.name)
            db.rows.insert_one(RawBSONDocument(source))
            actual = [raw_grouped(db, [{'$project': {'r': reduction(op, n, value)}}], None)
                      for op, n, value in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_n_memory(addresses, client):
    cases = list(product(OPERATORS, [12, 13], [1, 12, 13, Int64(2**63-1)]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.expression_n_memory
            connection.drop_database(db.name)
            db.rows.insert_one({'_id': 0, 'blob': 'x'*(8*1024*1024)})
            actual = [traced(db, [{'$project': {'r': {'$size': reduction(op, n, ['$blob']*count)}}}])
                      for op, count, n in cases]
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)
