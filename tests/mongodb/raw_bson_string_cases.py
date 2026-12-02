"""Compare string bytes without asking a driver to decode them as UTF-8."""
from itertools import product
import json
from pathlib import Path
import struct
from bson import BSON, Regex
from bson.raw_bson import RawBSONDocument
from pymongo.errors import OperationFailure
from aggregate_cases import compare
from expression_iteration_cases import observe

VALUES = [b'', b'a', b'a\0z', 'é'.encode(), '😀'.encode(), b'\xc3', b'\x80',
          b'\xc3X\xa9', b'\xf0X\x9fX\x98X\x80', b'\xc0\xaf', b'\xed\xa0\x80', b'a\xffz']


class RawString(bytes):
    pass


def document(**fields):
    elements = []
    for name, value in fields.items():
        if isinstance(value, RawString):
            elements.append(b'\x02' + name.encode() + b'\0' + struct.pack('<i', len(value) + 1) + value + b'\0')
        else:
            elements.append(BSON.encode({name: value})[4:-1])
    body = b''.join(elements)
    return RawBSONDocument(struct.pack('<i', len(body) + 5) + body + b'\0')


class RawDatabase:
    def __init__(self, database): self.database = database
    def __getattr__(self, name): return getattr(self.database, name)
    def command(self, *args, **kwargs):
        kwargs.setdefault('codec_options', self.database.codec_options)
        return self.database.command(*args, **kwargs)


def raw_bson_string_storage(addresses, client):
    expected = None
    cases = list(product(['$eq', '$lt', '$lte', '$gt', '$gte', '$ne'], VALUES, [None, 'value']))
    for address in reversed(addresses):
        # Error diagnostics can contain raw strings; data comparisons use .raw.
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.raw_bson_string_storage)
            connection.drop_database(db.name)
            rows = [document(_id=i, v=RawString(value), nested=document(v=RawString(value)),
                             array=[document(v=RawString(value))]) for i, value in enumerate(VALUES)]
            reply = db.command({'insert': 'rows', 'documents': rows})
            assert reply['n'] == len(rows) and 'writeErrors' not in reply
            db.rows.create_index([('v', 1)], name='value')
            actual = []
            for operator, value, hint in cases:
                query = {'v': document(**{operator: RawString(value)})}
                cursor = db.rows.find(query).sort('_id', 1).batch_size(1)
                if hint is not None: cursor = cursor.hint(hint)
                actual.append([row.raw.hex() for row in cursor])
            for direction in [-1, 1]:
                actual.append([row.raw.hex() for row in db.rows.find({}).sort('v', direction).hint('value').batch_size(1)])
            assert actual[0] is not None
            compare(actual, expected, cases + [('sort', -1), ('sort', 1)])
            expected = actual
            connection.drop_database(db.name)
    return len(cases) + 2


def raw_bson_string_identifiers(addresses, client):
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.raw_bson_string_identifiers)
            connection.drop_database(db.name)
            rows = [document(_id=RawString(value), v=i) for i, value in enumerate(VALUES)]
            reply = db.command({'insert': 'rows', 'documents': rows})
            assert reply['n'] == len(rows) and 'writeErrors' not in reply
            actual = []
            for value in VALUES:
                # Cursor checks filter truthiness; keep malformed bytes in the
                # nested raw predicate so that check cannot inflate the value.
                query = {'_id': document(**{'$eq': RawString(value)})}
                actual.append([row.raw.hex() for row in db.rows.find(query).batch_size(1)])
                reply = db.command({'insert': 'rows', 'documents': [document(_id=RawString(value), v=-1)]})
                actual.append([e['code'] for e in reply.get('writeErrors', [])])
                reply = db.command({'update': 'rows', 'updates': [{'q': query, 'u': {'$set': {'v': 99}}}]})
                actual.append((reply['n'], reply['nModified']))
                actual.append([row.raw.hex() for row in db.rows.find(query)])
                reply = db.command({'delete': 'rows', 'deletes': [{'q': query, 'limit': 1}]})
                actual.append(reply['n'])
            compare(actual, expected, list(range(len(actual)))); expected = actual
            assert list(db.rows.find({})) == []
            connection.drop_database(db.name)
    return 5 * len(VALUES)


def raw_bson_string_values(addresses, client):
    expressions = ['$v', {'$type': '$v'}, {'$binarySize': '$v'}, {'$bsonSize': {'v': '$v'}},
                   {'$eq': ['$v', '$v']}, {'$cmp': ['$v', 'a']}, ['$v', '$v'],
                   {'$getField': {'field': 'v', 'input': {'v': '$v'}}},
                   {'$setUnion': [['$v', '$v'], ['$v']]}, {'$sortArray': {'input': ['$v', 'a'], 'sortBy': 1}}]
    cases = list(product(VALUES, expressions, ['aggregate', 'projection', 'group', 'group_key', 'classic_key']))
    expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.raw_bson_string_values)
            connection.drop_database(db.name); actual = []; previous = None
            for value, expression, mode in cases:
                if previous != value:
                    db.rows.delete_many({})
                    reply = db.command({'insert': 'rows', 'documents': [document(_id=0, v=RawString(value))]})
                    assert reply['n'] == 1
                    previous = value
                actual.append(observe(db, expression, mode))
            compare(actual, expected, cases); expected = actual
            connection.drop_database(db.name)
    return len(cases)


def raw_bson_string_operators(addresses, client):
    rows = [json.loads(line) for line in Path(__file__).with_name('raw_string_observations.jsonl').read_text().splitlines()]
    assert len(rows) == 7432
    expected = [row['result'] for row in rows]
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.raw_bson_string_operators)
            connection.drop_database(db.name); actual = []; previous = None
            for row in rows:
                if row['source'] != previous:
                    db.rows.delete_many({})
                    reply = db.command({'insert': 'rows', 'documents': [document(_id=0, v=RawString(bytes.fromhex(row['source'])))]})
                    assert reply['n'] == 1 and 'writeErrors' not in reply
                    previous = row['source']
                expression = BSON(bytes.fromhex(row['expression'])).decode()['r']
                actual.append(json.loads(json.dumps(observe(db, expression, row['mode']))))
            compare(actual, expected, rows); expected = actual
            connection.drop_database(db.name)
    return len(rows)


def regex_result(db, query):
    try:
        reply = db.command({'find': 'rows', 'filter': query, 'projection': {'_id': 1}, 'batchSize': 101})
        return {'rows': [row.raw.hex() for row in reply['cursor']['firstBatch']]}
    except OperationFailure as error:
        return {'code': error.code, 'codeName': error.details.get('codeName')}


def raw_bson_string_regex(addresses, client):
    rows = [json.loads(line) for line in Path(__file__).with_name('raw_regex_observations.jsonl').read_text().splitlines()]
    assert len(rows) == 528
    patterns = ['a', '\0', RawString(b'\xff'), RawString(b'a\xff'), RawString(b'\xff\0'), None, 1, Regex('a', 'i')]
    options = ['', 'i', 'q', RawString(b'\xff'), RawString(b'i\xff'), None, 1]
    parsers = list(product(patterns, options, [False, True])); expected = None
    for address in reversed(addresses):
        with client(address, document_class=RawBSONDocument, unicode_decode_error_handler='replace') as connection:
            db = RawDatabase(connection.raw_bson_string_regex)
            connection.drop_database(db.name); actual = []; previous = None
            for row in rows:
                if row['source'] != previous:
                    db.rows.delete_many({})
                    reply = db.command({'insert': 'rows', 'documents': [document(_id=0, v=RawString(bytes.fromhex(row['source'])))]})
                    assert reply['n'] == 1
                    previous = row['source']
                actual.append(regex_result(db, RawBSONDocument(bytes.fromhex(row['query']))))
            compare(actual, [row['result'] for row in rows], rows)
            db.rows.delete_many({}); db.rows.insert_one({'_id': 0, 'v': 'a'})
            for pattern, option, reverse in parsers:
                fields = [('$regex', pattern), ('$options', option)]
                if reverse: fields.reverse()
                actual.append(regex_result(db, {'v': document(**dict(fields))}))
            compare(actual, expected, rows + parsers); expected = actual
            connection.drop_database(db.name)
    return len(rows) + len(parsers)


def raw_bson_string_safe_errors(addresses, client):
    # These requests abort the pinned reference; they are separate safety
    # checks, not successful-response compatibility comparisons.
    cases = json.loads(Path(__file__).with_name('raw_string_observations_provenance.json').read_text())['reference_abort_cases']
    with client(addresses[0], document_class=RawBSONDocument) as connection:
        db = RawDatabase(connection.raw_bson_string_safe_errors)
        connection.drop_database(db.name)
        for case in cases:
            db.rows.delete_many({})
            reply = db.command({'insert': 'rows', 'documents': [document(_id=0, v=RawString(bytes.fromhex(case['value'])))]})
            assert reply['n'] == 1
            result = json.loads(json.dumps(observe(db, case['expression'], case['mode'])))
            assert result == [['aggregate', 'error', 8, 'UnknownError']], (case, result)
            assert connection.admin.command('ping')['ok'] == 1
        connection.drop_database(db.name)
    return len(cases)
