"""Read-concern duplicates, deprecated BSON types and raw string diagnostics."""
import struct
from itertools import product
from bson import BSON, Int64, Timestamp
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument
from aggregate_cases import compare
from bulk_write_cases import canonical, raw_command
from read_concern_cases import bases
from raw_bson_string_cases import RawString
from transaction_command_raw_cases import wire_command
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame, exchange


def observe(rows, reference):
    """Runners retain the raw command and reply bytes."""


def typed(field, tag, data):
    body = bytes([tag]) + field.encode() + b'\0' + data
    return RawBSONDocument(struct.pack('<i', len(body)+5)+body+b'\0')


def commands():
    for base in bases():
        name = next(iter(base))
        prefix = list(base.items())
        end = [('$db', 'read_concern_raw')]
        for first, second in [({}, {}), (None, {}), ({}, None), (1, {}), ({}, 1),
                              ({'level': 'bad'}, {}), ({}, {'level': 'bad'})]:
            yield [name, 'outer duplicate', str(first), str(second)], rawdoc(prefix+[('readConcern', first), ('readConcern', second)]+end).raw
        for field, value in [('level', 'local'), ('provenance', 'clientSupplied'),
                             ('afterClusterTime', Timestamp(1, 2)), ('atClusterTime', Timestamp(1, 2)),
                             ('afterOpTime', {'ts': Timestamp(1, 2), 't': Int64(0)}), ('unknown', 1)]:
            for first, second in [(value, value), (None, value), (value, None), ('bad', value), (value, 'bad')]:
                concern = rawdoc([(field, first), (field, second)])
                yield [name, 'nested duplicate', field, str(first), str(second)], rawdoc(prefix+[('readConcern', concern)]+end).raw
        for field, value in [('ts', Timestamp(1, 2)), ('t', Int64(0)), ('unknown', 1)]:
            for first, second in [(value, value), (None, value), (value, None), ('bad', value), (value, 'bad')]:
                fields = [(field, first), (field, second)]
                if field != 'ts':
                    fields.append(('ts', Timestamp(1, 2)))
                if field != 't':
                    fields.append(('t', Int64(0)))
                concern = {'afterOpTime': rawdoc(fields)}
                yield [name, 'opTime duplicate', field, str(first), str(second)], rawdoc(prefix+[('readConcern', concern)]+end).raw
        for field, tag in product(['readConcern', 'level', 'provenance', 'afterClusterTime', 'atClusterTime', 'afterOpTime'], [6, 14]):
            value = b'' if tag == 6 else struct.pack('<i', 6)+b'local\0'
            element = typed(field, tag, value)
            if field == 'readConcern':
                body = rawdoc(prefix).raw[4:-1]+element.raw[4:-1]+rawdoc(end).raw[4:-1]
                command = struct.pack('<i', len(body)+5)+body+b'\0'
            else:
                command = rawdoc(prefix+[('readConcern', element)]+end).raw
            yield [name, 'raw type', field, tag], command
        for field, value in product(['readConcern', 'level', 'provenance'], [b'a\xff', b'a\0b', b'local']):
            concern = RawString(value) if field == 'readConcern' else rawdoc([(field, RawString(value))])
            yield [name, 'raw string', field, value.hex()], rawdoc(prefix+[('readConcern', concern)]+end).raw


def read_concern_raw(addresses, client):
    return compare_commands(addresses, list(commands()))


def read_concern_operations(addresses, client):
    before = rawdoc(list(bases()[1].items())).raw[4:-1]
    after = BSON.encode({'aggregate': 1, 'pipeline': [{'$currentOp': {}}], 'cursor': {'batchSize': 0}})[4:-1]
    old_database = BSON.encode({'$db': 'read_concern_raw'})[4:-1]
    database = BSON.encode({'$db': 'admin'})[4:-1]
    cases = []
    for label, command in commands():
        if label[0] != 'aggregate':
            continue
        body = command[4:-1]
        assert body.startswith(before) and body.endswith(old_database)
        body = after+body[len(before):-len(old_database)]+database
        cases.append((['operation source', *label[1:]], struct.pack('<i', len(body)+5)+body+b'\0'))
    prefix = [('aggregate', 1), ('pipeline', [{'$currentOp': {}}]), ('cursor', {'batchSize': 0})]
    for level in ['majority', 'available', 'linearizable', 'snapshot']:
        for first, second in [(level, None), (None, level), (level, level),
                              (level, 'local'), ('local', level)]:
            concern = rawdoc([('level', first), ('level', second)])
            command = rawdoc(prefix+[('readConcern', concern), ('$db', 'admin')]).raw
            cases.append((['operation level duplicate', first, second], command))
    return compare_commands(addresses, cases)


def compare_commands(addresses, cases):
    expected = None
    codec = CodecOptions(document_class=RawBSONDocument, unicode_decode_error_handler='replace')
    for address in reversed(addresses):
        captured, actual = [], []
        try:
            for label, command in cases:
                row = {'case': label, 'command': command.hex()}
                captured.append(row)
                encoded = wire_command(address, command)
                row['reply'] = encoded.hex()
                reply = RawBSONDocument(encoded, codec)
                actual.append(canonical(reply) if reply.get('ok') else encoded.hex())
                cursor = reply.get('cursor', {})
                if cursor.get('id'):
                    database, collection = cursor['ns'].split('.', 1)
                    raw_command(address, database, {'killCursors': collection, 'cursors': [cursor['id']]})
        finally:
            observe(captured, expected is None)
        compare(actual, expected, [label for label, _ in cases])
        expected = actual
    return len(cases)


def read_concern_wire(addresses, client):
    cases = []
    for base in bases():
        fields = [[('readConcern', {}), ('readConcern', {})],
                  [('readConcern', rawdoc([('level', 'local'), ('level', 'bad')]))],
                  [('readConcern', {'afterOpTime': {'ts': True, 't': Int64(0)}})],
                  [('readConcern', False)]]
        for number, extra in enumerate(fields):
            command = rawdoc(list(base.items())+extra+[('$db', 'read_concern_wire')]).raw
            for flags in [0, 1, 2, 3]:
                cases.append(([next(iter(base)), number, flags], frame(command, flags)))
    expected = None
    for address in reversed(addresses):
        rows = [{'case': label, 'frame': data.hex(), 'result': exchange(address, data)} for label, data in cases]
        observe(rows, expected is None)
        actual = [row['result'] for row in rows]
        compare(actual, expected, [label for label, _ in cases])
        expected = actual
    return len(cases)
