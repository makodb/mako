"""Reference wire captures and connection-scoped compressor negotiation."""
from pathlib import Path
from itertools import product
from bson import BSON
from bson.errors import InvalidBSON
from aggregate_cases import compare
from read_concern_cases import values
from compression_wire import connection, document, compressed, receive


def observe(rows, reference):
    """Runners retain complete attempted messages and response frames."""


def summary(reply):
    body = bytes.fromhex(reply['reply'])
    try:
        value = BSON(body).decode()
    except InvalidBSON:
        # A malformed field name can appear verbatim in MongoDB's error text.
        # Keep that reply byte-for-byte instead of requiring UTF-8 diagnostics.
        value = {}
    if 'maxWireVersion' in value:
        stable = {'ok': value['ok']}
        if 'compression' in value:
            stable['compression'] = value['compression']
        body = BSON.encode(stable)
    return {key: reply[key] for key in ['compressor', 'opcode', 'response_to', 'flags']} | {'reply': body.hex()}


def exchange(address, data, capture):
    capture['request'] = data.hex()
    capture['responses'] = []
    sentinel = document({'ping': 1, '$db': 'admin'}, request_id=9999)
    actual = []
    with connection(address) as wire, wire.makefile('rb') as reader:
        wire.sendall(data + sentinel)
        while True:
            try:
                reply = receive(reader)
            except ConnectionResetError:
                reply = None
            if reply is None:
                return {'closed': True, 'replies': actual}
            capture['responses'].append(reply)
            if reply['response_to'] == 9999:
                assert summary(reply) == {'compressor': None, 'opcode': 2013, 'response_to': 9999,
                                          'flags': 0, 'reply': BSON.encode({'ok': 1.0}).hex()}
                return {'closed': False, 'replies': actual}
            actual.append(summary(reply))


def compression_captured_frames(addresses, client):
    path = Path(__file__).resolve().parents[2] / 'crates/mako-mongodb/tests/fixtures/compression.tsv'
    cases = [BSON(bytes.fromhex(line)).decode() for line in path.read_text().splitlines()]
    expected = []
    for case in cases:
        value = case['expected']
        expected.append({'closed': value['closed'], 'replies': [
            {key: entry[key] for key in ['compressor', 'opcode', 'response_to', 'flags']} |
            {'reply': bytes(entry['reply']).hex()} for entry in value['replies']]})
    for number, address in enumerate(reversed(addresses)):
        captured, actual = [], []
        try:
            for case in cases:
                row = {'case': case['case']}; captured.append(row)
                actual.append(exchange(address, bytes(case['input']), row))
        finally:
            observe(captured, number == 0)
        compare(actual, expected, [case['case'] for case in cases])
    return len(cases)


def compression_negotiation(addresses, client):
    offers = values() + [[], ['snappy'], ['zlib'], ['zstd'], ['noop'], ['unknown'],
                        ['zlib', 'snappy', 'zstd'], ['zstd', 'zlib', 'snappy'],
                        ['zlib', 'zlib'], ['unknown', 'zlib']]
    offers += [[value] for value in values()] + [['zlib', value] for value in values()]
    cases = list(product(['hello', 'isMaster', 'ismaster'], [None, 1, 2, 3], range(len(offers))))
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for name, algorithm, index in cases:
                commands = [
                    {'hello': 1, 'compression': ['snappy', 'zstd', 'snappy'], '$db': 'admin'},
                    {name: 1, 'compression': offers[index], '$db': 'admin'},
                    {name: 1, '$db': 'admin'},
                ]
                messages = [document(command, request_id=i+1) for i, command in enumerate(commands)]
                if algorithm is not None:
                    messages = [compressed(message, algorithm) for message in messages]
                row = {'case': [name, algorithm, index]}; captures.append(row)
                actual.append(exchange(address, b''.join(messages), row))
        finally:
            observe(captures, expected is None)
        compare(actual, expected, cases); expected = actual
    return len(cases)
