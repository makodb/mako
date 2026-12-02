"""Minimum/maximum N selection with raw BSON ties and bounded storage."""
from itertools import product
from bson import Decimal128, Int64
from aggregate_cases import compare
from group_cases import grouped
import group_n_cases

OPERATORS = ['$minN', '$maxN']


def group_minmax_parser(addresses, client):
    return group_n_cases.group_n_parser(addresses, client, operators=OPERATORS)


def group_minmax_initializers(addresses, client):
    return group_n_cases.group_n_initializers(addresses, client, operators=OPERATORS)


def group_minmax_roots(addresses, client):
    return group_n_cases.group_n_roots(addresses, client, operators=OPERATORS)


def group_minmax_values(addresses, client):
    return group_n_cases.group_n_values(addresses, client, operators=OPERATORS)


def group_minmax_evaluation(addresses, client):
    return group_n_cases.group_n_evaluation(addresses, client, operators=OPERATORS)


def group_minmax_bson(addresses, client):
    return group_n_cases.group_n_bson(addresses, client, operators=OPERATORS)


def group_minmax_memory(addresses, client):
    return group_n_cases.group_n_memory(addresses, client, operators=OPERATORS)


def group_minmax_cursors(addresses, client):
    return group_n_cases.group_n_cursors(addresses, client, operators=OPERATORS)


def group_minmax_dynamic(addresses, client):
    return group_n_cases.group_n_dynamic(addresses, client, operators=OPERATORS)


def group_minmax_keys(addresses, client):
    return group_n_cases.group_n_keys(addresses, client, operators=OPERATORS)


def tie_sequences():
    for length in [8, 17, 33, 65]:
        zeros = [Decimal128(f'0E-{i}') for i in range(length)]
        yield zeros
        yield list(reversed(zeros))
        yield [-1] + zeros + [1]
        yield zeros + [-1, 1]
        yield zeros + [1, -1]
        yield [-1, 1] + zeros
        yield [Decimal128(str(i % 5) + '.' + '0' * (i // 5 + 1)) for i in range(length)]
        yield [[value] for value in zeros] + [[-1], [1]]
    zeros = [0, Int64(0), 0., -0., Decimal128('0'), Decimal128('-0'),
             Decimal128('0.0'), Decimal128('-0.00')]
    yield zeros
    yield list(reversed(zeros))
    yield [-1] + zeros + [1]
    yield zeros + [-1, 1]
    yield zeros + [1, -1]
    yield [-1, 1] + zeros


def group_minmax_ties(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address) as connection:
            db = connection.group_minmax_ties
            connection.drop_database(db.name)
            results, labels = [], []
            for sequence, values in enumerate(tie_sequences()):
                db.rows.drop()
                db.rows.insert_many([{'_id': i, 'v': value} for i, value in enumerate(values)])
                for op, n, classic in product(OPERATORS, [1, 2, 3, 5, 8, 15, 16, 17, 31, 32, 33, 64, 65, 100, Int64(2**63-1)], [False, True]):
                    pipeline = [{'$sort': {'_id': 1}}] + ([{'$set': {'unused': 1}}] if classic else []) + [
                        {'$group': {'_id': None, 'n': {op: {'n': n, 'input': '$v'}}}}]
                    results.append(grouped(db, pipeline))
                    labels.append((sequence, op, n, classic))
            compare(results, expected, labels)
            expected = results
            connection.drop_database(db.name)
    return len(labels)
