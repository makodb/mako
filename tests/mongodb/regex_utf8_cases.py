"""Regex expressions on valid and invalid string bytes, literal and stored."""
from itertools import product

from bson import BSON

from aggregate_cases import compare
from compression_cases import exchange
from legacy_bson_cases import normalize
from raw_bson_string_cases import RawString, VALUES, document
from wire_bson_cases import raw_message


def observe(rows, reference):
    pass


def regex_utf8_inputs(addresses, client):
    patterns = ['', '.', 'a', r'\C', '(?<=a).', '(.)', '^a', '(?=(.))']
    variants = list(product(patterns, ['$regexFind', '$regexFindAll', '$regexMatch'],
                            [False, True], ['project', 'group', 'classic']))
    expected = None
    for address in reversed(addresses):
        actual, rows = [], []
        def request(label, command):
            row = {'case': label}
            rows.append(row)
            result = exchange(address, raw_message(BSON.encode(command)), row)
            row['result'] = result
            actual.append(normalize(result))
        try:
            with client(address) as setup:
                db = 'regex_utf8_inputs'
                setup.drop_database(db)
                for index, value in enumerate(VALUES):
                    setup[db].rows.delete_many({})
                    request(['setup', value.hex()], {
                        'insert': 'rows', 'documents': [document(_id=index, input=RawString(value))],
                        '$db': db})
                    for pattern, operator, literal, mode in variants:
                        argument = document(**{'$literal': RawString(value)}) if literal else '$input'
                        expression = {operator: {'input': argument, 'regex': pattern}}
                        stage = ({'$project': {'r': expression}} if mode == 'project' else
                                 {'$group': {'_id': None, 'r': {'$first': expression}}})
                        pipeline = ([{'$set': {'unused': 1}}] if mode == 'classic' else []) + [stage]
                        request([value.hex(), pattern, operator, literal, mode], {
                            'aggregate': 'rows', 'pipeline': pipeline,
                            'cursor': {'batchSize': 100}, '$db': db})
                setup.drop_database(db)
        finally:
            observe(rows, expected is None)
        compare(actual, expected, [row['case'] for row in rows])
        expected = actual
    return len(VALUES) * (1 + len(variants))
