"""Replacement byte payloads and output limits, including malformed UTF-8."""
from itertools import product
import json
from pathlib import Path
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from expression_iteration_cases import observe
from expression_replace_all_cases import expression
from raw_bson_string_cases import RawDatabase, RawString, VALUES, document


def expression_replace_all_bytes(addresses, client):
    cases = list(product(VALUES, VALUES, [b'', b'X', b'\x80', 'é'.encode()],
                         ['aggregate', 'projection', 'group', 'group_key']))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument,
                    unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_bytes)
            connection.drop_database(db.name)
            actual = []
            previous = None
            for value, find, replacement, mode in cases:
                if value != previous:
                    db.rows.delete_many({})
                    db.rows.insert_one(document(_id=0, v=RawString(value)))
                    previous = value
                expr = expression('$v', document(**{'$literal': RawString(find)}),
                                  document(**{'$literal': RawString(replacement)}))
                actual.append(observe(db, expr, mode))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_buffer_limits(addresses, client):
    cases = list(product([16*1024*1024, 125*1024*1024], [-1, 0, 1],
                         ['matched', 'empty'], ['aggregate', 'projection', 'group', 'group_key']))
    expected = None
    for address in reversed(addresses):
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.expression_replace_all_buffer_limits
            connection.drop_database(db.name)
            actual = []
            for boundary, delta, kind, mode in cases:
                # Eight large replacement chunks reach either boundary while
                # every operand and source document stays below 16 MiB.
                length, tail = divmod(boundary + delta, 8)
                source = 'x'*8 + 'z'*tail if kind == 'matched' else 'x'*7
                db.rows.delete_many({})
                db.rows.insert_one({'_id': 0, 'v': source, 'replacement': 'Y'*length})
                expr = expression('$v', 'x' if kind == 'matched' else '', '$replacement')
                actual.append(observe(db, {'$binarySize': expr}, mode))
            compare(actual, expected, cases)
            expected = actual
            connection.drop_database(db.name)
    return len(cases)


def expression_replace_all_generated_bytes(addresses, client):
    cases = [json.loads(line) for line in
             Path(__file__).with_name('replace_all_byte_observations.jsonl').read_text().splitlines()]
    expected = [case['result'] for case in cases]
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument,
                    unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.expression_replace_all_generated_bytes)
            connection.drop_database(db.name)
            actual = []
            previous = None
            for case in cases:
                source = case['source']
                if source != previous:
                    db.rows.delete_many({})
                    row = (document(_id=0, v=source['text']) if isinstance(source, dict) else
                           document(_id=0, v=RawString(bytes.fromhex(source))))
                    db.rows.insert_one(row)
                    previous = source
                if case['kind'] == 'update':
                    reply = db.command({'update': 'rows', 'updates': [{'q': {}, 'u': [{'$set': {
                        'v': expression('$v', '', source['insert'])}}]}]})
                    result = {'n': reply['n'], 'nModified': reply.get('nModified'),
                              'errors': [(v['code'], v.get('codeName')) for v in reply.get('writeErrors', [])]}
                else:
                    expr = RawBSONDocument(bytes.fromhex(case['expr']))['r']
                    result = observe(db, expr, case['mode'])
                actual.append(json.loads(json.dumps(result)))
            compare(actual, expected, cases)
            connection.drop_database(db.name)
    return len(cases)
