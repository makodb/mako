"""Ordered and raw BSON read preferences, plus command frame behavior."""
import struct
from itertools import product
from bson import BSON, Int64
from aggregate_cases import compare
from read_concern_cases import bases
from read_concern_raw_cases import typed
from raw_bson_string_cases import RawString
from transaction_command_raw_cases import wire_command
from transaction_generic_cases import rawdoc
from transaction_generic_wire_cases import frame, exchange
from bulk_write_cases import canonical, raw_command
from bson.codec_options import CodecOptions
from bson.raw_bson import RawBSONDocument


def observe(rows, reference):
    """Runners retain raw request/reply bytes."""


def commands():
    for base in bases():
        name = next(iter(base)); prefix = list(base.items()); end = [('$db', 'read_preference_raw')]
        good = {'mode': 'secondary'}
        for first, second in [(good, good), (None, good), (good, None), (1, good), (good, 1),
                              ({'mode': 'bad'}, good), (good, {'mode': 'bad'}), ({}, good)]:
            yield [name, 'outer duplicate', str(first), str(second)], rawdoc(prefix+[('$readPreference', first), ('$readPreference', second)]+end).raw
        for field, value in [('mode', 'secondary'), ('tags', [{}]), ('hedge', {'enabled': False}),
                             ('maxStalenessSeconds', Int64(90)), ('$_isPretargeted', True), ('unknown', 1)]:
            for first, second in [(value, value), (None, value), (value, None), ('bad', value), (value, 'bad')]:
                fields = [(field, first), (field, second)]
                if field != 'mode':
                    fields.insert(0, ('mode', 'secondary'))
                preference = rawdoc(fields)
                yield [name, 'nested duplicate', field, str(first), str(second)], rawdoc(prefix+[('$readPreference', preference)]+end).raw
        for first, second in [(True, True), (None, True), (True, None), ('bad', True), (True, 'bad')]:
            preference = {'mode': 'secondary', 'hedge': rawdoc([('enabled', first), ('enabled', second)])}
            yield [name, 'hedge duplicate', str(first), str(second)], rawdoc(prefix+[('$readPreference', preference)]+end).raw
        preference = {'mode': 'secondary', 'tags': [rawdoc([('dc', 'west'), ('dc', 'east')])]}
        yield [name, 'tag duplicate'], rawdoc(prefix+[('$readPreference', preference)]+end).raw
        for field, tag in product(['$readPreference', 'mode', 'tags', 'hedge', 'maxStalenessSeconds', '$_isPretargeted'], [6, 14]):
            value = b'' if tag == 6 else struct.pack('<i', 10)+b'secondary\0'
            element = typed(field, tag, value)
            if field == '$readPreference':
                body = rawdoc(prefix).raw[4:-1]+element.raw[4:-1]+rawdoc(end).raw[4:-1]
                command = struct.pack('<i', len(body)+5)+body+b'\0'
            else:
                inner = (b'' if field == 'mode' else BSON.encode({'mode': 'secondary'})[4:-1])+element.raw[4:-1]
                preference = RawBSONDocument(struct.pack('<i', len(inner)+5)+inner+b'\0')
                command = rawdoc(prefix+[('$readPreference', preference)]+end).raw
            yield [name, 'raw type', field, tag], command
        for field, value in product(['$readPreference', 'mode', 'tags'], [b'a\xff', b'a\0b', b'secondary']):
            preference = RawString(value) if field == '$readPreference' else rawdoc(
                ([('mode', 'secondary')] if field != 'mode' else [])+[(field, RawString(value))])
            yield [name, 'raw string', field, value.hex()], rawdoc(prefix+[('$readPreference', preference)]+end).raw


def read_preference_raw(addresses, client):
    expected = None; cases = list(commands())
    codec = CodecOptions(document_class=RawBSONDocument, unicode_decode_error_handler='replace')
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for label, command in cases:
                row = {'case': label, 'command': command.hex()}; captures.append(row)
                reply = wire_command(address, command); row['reply'] = reply.hex()
                value = RawBSONDocument(reply, codec)
                actual.append(canonical(value) if value.get('ok') else reply.hex())
                cursor = value.get('cursor', {})
                if cursor.get('id'):
                    raw_command(address, 'read_preference_raw', {'killCursors': 'rows', 'cursors': [cursor['id']]})
        finally:
            observe(captures, expected is None)
        compare(actual, expected, [label for label, _ in cases]); expected = actual
    return len(cases)


def read_preference_wire(addresses, client):
    cases = []
    for base in bases():
        variants = [[('$readPreference', {'mode': 'secondary'}), ('$readPreference', {'mode': 'secondary'})],
                    [('$readPreference', rawdoc([('mode', 'secondary'), ('mode', 'bad')]))],
                    [('$readPreference', {'mode': 'primary', 'hedge': {'enabled': True}})],
                    [('$readPreference', False)]]
        for number, extra in enumerate(variants):
            command = rawdoc(list(base.items())+extra+[('$db', 'read_preference_wire')]).raw
            for flags in [0, 1, 2, 3]:
                cases.append(([next(iter(base)), number, flags], frame(command, flags)))
    expected = None
    for address in reversed(addresses):
        rows = [{'case': label, 'frame': data.hex(), 'result': exchange(address, data)} for label, data in cases]
        observe(rows, expected is None)
        actual = [row['result'] for row in rows]
        compare(actual, expected, [label for label, _ in cases]); expected = actual
    return len(cases)
