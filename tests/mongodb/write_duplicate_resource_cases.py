"""Duplicate-key metadata participates in write-error BSON size limits."""
import hashlib
from itertools import product
from bson import BSON, Binary
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import raw_command, canonical
from write_reply_cases import summarize


def observe(rows, reference):
    pass


def write_duplicate_resources(addresses, client):
    expected = None
    concerns = [{'w': 1}, {'w': 0}, {'w': 0, 'j': True}]
    for address in reversed(addresses):
        actual, labels, captures = [], [], []
        with client(address, socketTimeoutMS=600000) as connection:
            db = connection.write_duplicate_resources
            for kind, ordered, concern, size, repetitions in product(['insert', 'update'], [False, True], range(3), [524288, 5600000], [1, 3]):
                connection.drop_database(db.name)
                value = Binary(b'a' * size)
                db.rows.insert_many([{'_id': 0, 'n': value}, {'_id': 1, 'n': 1}, {'_id': 2, 'n': 2}, {'_id': 4, 'n': 4}])
                db.rows.create_index('n', name='unique_n', unique=True)
                if kind == 'insert':
                    command = {'insert': 'rows', 'documents': [{'_id': 100, 'n': 100}] + [{'_id': 3 + i * 2, 'n': value} for i in range(repetitions)] + [{'_id': 101, 'n': 101}]}
                else:
                    command = {'update': 'rows', 'updates': [{'q': {'_id': i}, 'u': {'$set': {'n': value}} if i == 4 else {'$set': {'visited': True}}} for i in [1] + [4] * repetitions + [2]]}
                command.update(ordered=ordered, writeConcern=concerns[concern])
                raw = raw_command(address, db.name, command)
                result = summarize(BSON(raw.raw).decode())
                stored = [hashlib.sha256(row.raw).hexdigest() for row in db.rows.with_options(codec_options=CodecOptions(document_class=RawBSONDocument)).find().sort('_id', 1)]
                metadata = [{key: hashlib.sha256(error[key].raw).hexdigest() for key in ['keyPattern', 'keyValue'] if key in error} for error in raw.get('writeErrors', [])]
                label = [kind, ordered, concern, size, repetitions]
                entry = {'case': label, 'command_sha256': hashlib.sha256(BSON.encode(command)).hexdigest(),
                         'result': result, 'metadata_sha256': metadata, 'rows_sha256': stored,
                         'reply_size': len(raw.raw), 'reply_sha256': hashlib.sha256(bytes.fromhex(canonical(raw))).hexdigest()}
                captures.append(entry)
                actual.append(entry)
                labels.append(label)
            connection.drop_database(db.name)
        observe(captures, expected is None)
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
