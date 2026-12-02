"""Top/bottom accumulators, sort keys, N initializers and input ownership."""
from itertools import product
from bson import BSON, Decimal128, Int64
from aggregate_cases import compare
from group_cases import grouped
from group_n_cases import traced
from group_minmax_cases import tie_sequences
import group_n_cases

OPERATORS = ['$top', '$bottom', '$topN', '$bottomN']
N_OPERATORS = ['$topN', '$bottomN']


def ranked(operator, n, output, sort=None):
    operand = {'sortBy': {'_id': 1} if sort is None else sort, 'output': output}
    if operator.endswith('N'):
        operand['n'] = n
    return {operator: operand}


def group_ranked_n_initializers(addresses, client):
    return group_n_cases.group_n_initializers(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_roots(addresses, client):
    return group_n_cases.group_n_roots(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_values(addresses, client):
    return group_n_cases.group_n_values(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_evaluation(addresses, client):
    return group_n_cases.group_n_evaluation(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_bson(addresses, client):
    return group_n_cases.group_n_bson(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_memory(addresses, client):
    return group_n_cases.group_n_memory(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_cursors(addresses, client):
    return group_n_cases.group_n_cursors(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_dynamic(addresses, client):
    return group_n_cases.group_n_dynamic(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_n_keys(addresses, client):
    return group_n_cases.group_n_keys(addresses, client, operators=N_OPERATORS, make=ranked)


def group_ranked_parser(addresses, client):
    bad = {'$unknown': 1}
    operands = [None, False, 1, 'x', [], [1], {}, {'output': '$v'}, {'n': 2},
                {'sortBy': {'v': 1}}, {'other': 1}, {'input': '$v', 'n': 2, 'sortBy': {'v': 1}},
                {'output': bad}, {'n': bad}, {'n': bad, 'output': bad}, {'output': bad, 'n': bad},
                {'sortBy': 1}, {'n': bad, 'sortBy': 1}, {'output': bad, 'sortBy': 1},
                {'output': bad, 'sortBy': 1, 'n': bad}, {'sortBy': 1, 'output': bad, 'n': bad},
                {'output': '$v', 'sortBy': 1}, {'n': 1, 'sortBy': 1}, {'n': 1, 'output': bad},
                {'n': 1, 'output': bad, 'sortBy': {'v': 0}},
                {'n': bad, 'output': '$v', 'sortBy': {'v': 0}},
                {'n': 1, 'output': bad, 'sortBy': {'v': 1}, 'extra': 1},
                {'extra': 1, 'n': 1, 'output': bad, 'sortBy': {'v': 1}},
                {'sortBy': {'v': 0}}, {'sortBy': {'v': 0}, 'n': 1},
                {'sortBy': {'v': 0}, 'n': bad, 'output': '$v'}]
    sorts = [None, False, 1, 'x', {}, [], [1], ['v'], [{'v': 1}], {'v': 1}, {'v': -1},
             {'v': 0}, {'v': 1.0}, {'v': True}, {'': 1}, {'$natural': 1},
             {'v': {'$meta': 'textScore'}}, {'v': {'$meta': 'randVal'}},
             {f'k{i}': 1 for i in range(33)}]
    cases = []
    for op in OPERATORS:
        shapes = operands + [ranked(op, 2, '$v', sort)[op] if sort is not None else
                            dict(ranked(op, 2, '$v')[op], sortBy=None) for sort in sorts]
        shapes += [ranked(op, 0, {'$size': 1})[op], ranked(op, {'$size': 1}, '$v')[op],
                   ranked(op, 2, bad)[op], ranked(op, 2, '$$UNKNOWN')[op]]
        cases += list(product([op], shapes, [False, True], ['rows', 'empty', 'missing'], [0, 101]))
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_parser
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': i} for i in range(3)])
            db.create_collection('empty')
            results = [traced(db, ([{'$set': {'unused': 1}}] if classic else []) +
                             [{'$group': {'_id': None, 'n': {op: operand}}}], collection, batch)
                       for op, operand, classic, collection, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)


def group_ranked_order(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_order
            connection.drop_database(db.name)
            results, labels = [], []
            for sequence, values in enumerate(tie_sequences()):
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'k': value} for i, value in enumerate(values)])
                for op, classic, sort in product(OPERATORS, [False, True], [{'k': 1}, {'k': -1}, {'k': 1, '_id': -1}]):
                    for n in ([1, 2, 3, 16, 17, 33, 100] if op.endswith('N') else [1]):
                        pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                            {'$group': {'_id': None, 'n': ranked(op, n, '$_id', sort)}}]
                        results.append(grouped(db, pipeline))
                        labels.append((sequence, op, n, classic, sort))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)


def group_ranked_errors(addresses, client):
    switch = {'$switch': {'branches': [{'case': {'$eq': ['$_id', 0]}, 'then': 7}]}}
    outputs = ['$v', switch, {'$size': '$v'}]
    sorts = [{'_id': 1}, {'_id': -1}, {'a': 1, 'b': 1}, {'score': {'$meta': 'textScore'}}]
    cases = [(op, output, sort, n, classic, collection, batch)
             for op, output, sort, n, classic, collection, batch in
             product(OPERATORS, outputs, sorts, [1, 0, '$missing'], [False, True],
                     ['rows', 'empty', 'missing'], [0, 101]) if op.endswith('N') or n == 1]
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_ranked_errors
            connection.drop_database(db.name)
            db.rows.insert_many([{'_id': i, 'v': v, 'a': [1, 2], 'b': [3, 4]}
                                 for i, v in enumerate([[1], 1, [1, 2]])])
            db.create_collection('empty')
            results = [traced(db, [{'$sort': {'_id': 1}}] +
                             ([{'$set': {'unused': 1}}] if classic else []) +
                             [{'$group': {'_id': None, 'n': ranked(op, n, output, sort)}}], collection, batch)
                       for op, output, sort, n, classic, collection, batch in cases]
            compare(results, expected, cases)
            expected = results
            connection.drop_database(db.name)
    return len(cases)
