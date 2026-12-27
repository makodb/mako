"""Raw BSON and optional-field interactions for standalone transaction endings."""
from itertools import product
import socket
import struct
from bson import BSON, Binary, Decimal128, Int64, Timestamp
from raw_bson_string_cases import document, RawString


def observe(rows, reference): pass


def wire_command(address, encoded):
    host, port = address.rsplit(':', 1)
    with socket.create_connection((host, int(port)), timeout=30) as wire, wire.makefile('rb') as reader:
        body = b'\0'*5 + encoded
        wire.sendall(struct.pack('<iiii', len(body)+16, 1, 0, 2013)+body)
        header = reader.read(16)
        assert len(header) == 16
        size, _, response, opcode = struct.unpack('<iiii', header)
        assert response == 1 and opcode == 2013 and 21 <= size <= 48_000_000
        body = reader.read(size-16)
        assert len(body) == size-16 and body[:5] == b'\0'*5
        return body[5:]


def requests():
    sid = {'id': Binary(bytes([231])*16, 4)}
    for name in ['commitTransaction', 'abortTransaction']:
        for field in ['recoveryToken','commitTimestamp','readConcern','writeConcern','help','maxTimeMS',
                      'apiVersion','apiStrict','apiDeprecationErrors','lsid','txnNumber','autocommit']:
            for tag, value in [(6, b''), (14, struct.pack('<i', 2)+b'x\0')]:
                prefix = BSON.encode({name: 1})[4:-1]
                suffix = BSON.encode({'$db': 'admin'})[4:-1]
                body = prefix+bytes([tag])+field.encode()+b'\0'+value+suffix
                yield [name, field, 'raw type', tag], struct.pack('<i', len(body)+5)+body+b'\0'
        for value, path in product([b'x\xff', b'a\0b'], ['apiVersion','recoveryShardId','level','provenance','w']):
            raw = RawString(value)
            fields = {'apiVersion': {'apiVersion': raw},
                'recoveryShardId': {'recoveryToken': document(recoveryShardId=raw)},
                'level': {'readConcern': document(level=raw)},
                'provenance': {'readConcern': document(provenance=raw)},
                'w': {'writeConcern': document(w=raw)}}[path]
            yield [name, path, value.hex()], document(**{name: 1, **fields, '$db': 'admin'}).raw
        for version, strict, deprecated in product([None, '1', '2', 'x'], [None, False, True], [None, False, True]):
            command = {name: 1, 'apiVersion': version, 'apiStrict': strict, 'apiDeprecationErrors': deprecated, '$db': 'admin'}
            yield [name, 'API combination', version, strict, deprecated], BSON.encode(command)
        for level, fields in product(['local','majority','snapshot','available','linearizable'],
                [{}, {'afterClusterTime': Timestamp(1,1)}, {'atClusterTime': Timestamp(1,1)},
                 {'afterOpTime': {'ts': Timestamp(1,1), 't': Int64(1)}},
                 {'afterClusterTime': Timestamp(0,0)}, {'afterClusterTime': Timestamp(1,1), 'atClusterTime': Timestamp(1,1)}]):
            yield [name, 'read concern', level, str(fields)], BSON.encode({name: 1, 'readConcern': {'level': level, **fields}, '$db':'admin'})
        for value in [Int64(-1), Int64(0), Int64(2**63-1)]:
            for fields in [{}, {'autocommit': False}, {'autocommit': True}, {'startTransaction': True}, {'coordinator': True}]:
                yield [name, 'transaction metadata', value, str(fields)], BSON.encode({name:1,'lsid':sid,'txnNumber':value,**fields,'$db':'admin'})
        for fields in [{'id':sid['id'],'txnUUID':sid['id']}, {'id':sid['id'],'txnNumber':Int64(1)},
                       {'id':sid['id'],'txnUUID':sid['id'],'txnNumber':Int64(1)}]:
            for metadata in [{}, {'txnNumber':Int64(1)}, {'txnNumber':Int64(1),'autocommit':False}]:
                yield [name,'child session',str(fields),str(metadata)], BSON.encode({name:1,'lsid':fields,**metadata,'$db':'admin'})
        for value in [-1, 0, 1, 2**31, float('nan'), float('inf'), Decimal128('NaN'), Decimal128('Infinity')]:
            for fields in [{}, {'help':True}, {'readConcern':{'unknown':1}}, {'writeConcern':{'w':2}}, {'lsid':sid,'txnNumber':Int64(1)}]:
                yield [name,'deadline',str(value),str(fields)], BSON.encode({name:1,'maxTimeMS':value,**fields,'$db':'admin'})


def transaction_raw_commands(addresses, client):
    cases = list(requests()); expected = None
    for address in reversed(addresses):
        captures = []
        for label, command in cases:
            reply = wire_command(address, command)
            captures.append({'case':label,'command':command.hex(),'reply':reply.hex()})
        observe(captures, expected is None)
        actual = [row['reply'] for row in captures]
        if expected is not None:
            differences = [(cases[i][0], actual[i], expected[i]) for i in range(len(cases)) if actual[i] != expected[i]]
            assert not differences, differences[:10]
        expected = actual
    return len(cases)
