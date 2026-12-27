"""Equal-key scans and partial writes across restarts and record replacement."""
from itertools import product
from pathlib import Path
import socket
import subprocess
import tempfile

from bson import BSON
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command


def observe(rows, reference):
    """Artifact runners retain complete commands, replies and stored BSON."""


def _document(identifier):
    return {'_id': identifier, 'n': identifier % 4 - 1, 'm': identifier % 5,
            'mark': 1, 'hits': 0}


def _command(collection, action):
    query = {'$or': [{'n': {'$lt': 0}}, {'n': {'$gt': 1}}]}
    single = {'q': {'n': 2}, 'hint': 'n_idx'}
    if action == 'partial':
        return 'record_order', {'update': collection, 'updates': [{
            'q': query, 'u': [{'$set': {
                'out': {'$divide': [1, {'$subtract': ['$m', 2]}]},
                'n': {'$add': ['$n', 1]}}}], 'multi': True, 'hint': 'n_idx'}]}
    if action == 'update_one':
        return 'record_order', {'update': collection, 'updates': [
            {**single, 'u': {'$inc': {'hits': 1}}}]}
    if action == 'delete_one':
        return 'record_order', {'delete': collection, 'deletes': [{**single, 'limit': 1}]}
    if action == 'find_modify':
        return 'record_order', {'findAndModify': collection, 'query': {'n': 2},
                               'hint': 'n_idx', 'update': {'$inc': {'hits': 1}}, 'new': True}
    if action == 'bulk':
        return 'admin', {'bulkWrite': 1, 'ops': [
            {'update': 0, 'filter': {'n': 2}, 'hint': 'n_idx',
             'updateMods': {'$inc': {'hits': 1}}},
            {'delete': 0, 'filter': {'n': 2}, 'hint': 'n_idx'}],
            'nsInfo': [{'ns': f'record_order.{collection}'}], 'errorsOnly': False}
    assert action == 'moving'
    return 'record_order', {'update': collection, 'updates': [
        {'q': query, 'u': {'$inc': {'n': 2}}, 'multi': True, 'hint': 'n_idx'}]}


def record_order_suite(binary, mongod, results, client, process, wait_ready,
                       legacy_binary=None):
    """Four starts per server. Optional legacy binary supplies the initial data."""
    codec = CodecOptions(document_class=RawBSONDocument)
    layouts = list(product(['early', 'late'], [1, -1],
                           ['partial', 'update_one', 'delete_one', 'find_modify', 'bulk', 'moving']))
    insertion = [4, 1, 7, 2, 9, 5, 0, 11, 3, 8, 6, 10]
    expected = None
    for engine in ['reference', 'mako']:
        captured, actual, labels = [], [], []
        with tempfile.TemporaryDirectory(prefix=f'mongodb-record-order-{engine}-') as directory:
            data = Path(directory) / 'data'
            data.mkdir()
            for phase in range(4):
                with socket.socket() as reservation:
                    reservation.bind(('127.0.0.1', 0))
                    port = reservation.getsockname()[1]
                if engine == 'reference':
                    arguments = [str(mongod), '--dbpath', str(data), '--bind_ip', '127.0.0.1',
                                 '--port', str(port), '--nounixsocket']
                else:
                    executable = legacy_binary if phase == 0 and legacy_binary else binary
                    arguments = [str(executable), '--dbpath', str(data), '--bind', f'127.0.0.1:{port}']
                address = f'127.0.0.1:{port}'
                with (results / f'record-order-{engine}-{phase}.log').open('w') as log:
                    with process(arguments, stdout=log, stderr=subprocess.STDOUT) as child:
                        wait_ready(address, child)
                        with client(address) as connection:
                            for number, (timing, direction, action) in enumerate(layouts):
                                name = f'rows_{number}'
                                collection = connection.record_order[name]
                                if phase == 0:
                                    collection.insert_many([_document(i) for i in insertion[:8]])
                                    if timing == 'early':
                                        collection.create_index([('n', direction)], name='n_idx')
                                if phase == 1:
                                    collection.insert_many([_document(i) for i in insertion[8:]])
                                    if timing == 'late':
                                        collection.create_index([('n', direction)], name='n_idx')
                                if phase == 2:
                                    assert collection.delete_one({'_id': 7}).deleted_count == 1
                                    collection.insert_one(_document(7))
                                    database, command = _command(name, action)
                                else:
                                    database = 'record_order'
                                    command = {'find': name, 'hint': '_id_' if phase == 0 and timing == 'late' else 'n_idx'}
                                reply = raw_command(address, database, command)
                                stored = [row.raw.hex() for row in collection.with_options(
                                    codec_options=codec).find().sort('_id', 1)]
                                label = [phase, timing, direction, action]
                                labels.append(label)
                                actual.append([canonical(reply), stored])
                                captured.append({'case': label, 'database': database,
                                                 'command': BSON.encode(command).hex(),
                                                 'reply': reply.raw.hex(), 'rows': stored})
        observe(captured, engine == 'reference')
        compare(actual, expected, labels)
        expected = actual
    return len(actual)
