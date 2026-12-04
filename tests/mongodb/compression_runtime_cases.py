"""Compressed command execution, cursor ownership and bounded malformed payloads."""
import json
import hashlib
from pathlib import Path
import random
import struct
import zlib
from itertools import product
from bson import BSON, Int64
from aggregate_cases import compare
from compression_cases import exchange
from compression_wire import MAX_MESSAGE, compress, compressed, connection, document, receive, decompress
from transaction_generic_wire_cases import frame


def observe(rows, reference):
    """Retain sent and received frames, including attempted failing operations."""


def corrupted_messages():
    cases = []
    for algorithm in [1, 2, 3]:
        plain = document({'ping': 1, '$db': 'admin', 'comment': 'abcdefgh' * 8})
        payload = compress(plain[16:], algorithm)
        variants = [('truncate', i, payload[:i]) for i in range(len(payload))]
        variants += [('flip', [i, mask], payload[:i]+bytes([payload[i] ^ mask])+payload[i+1:])
                     for i, mask in product(range(len(payload)), [1, 128])]
        variants += [('trailing', i, payload+tail) for i, tail in enumerate([b'\0', b'junk', payload])]
        for name, index, damaged in variants:
            cases.append(([algorithm, name, index], compressed(plain, algorithm, payload=damaged)))
        for offset in [-10, -1, 1, 10]:
            cases.append(([algorithm, 'size', offset], compressed(plain, algorithm, size=len(plain)-16+offset)))
        checksum = document({'ping': 1, '$db': 'admin'}, flags=1)
        checksum = checksum[:-1]+bytes([checksum[-1] ^ 1])
        cases.append(([algorithm, 'checksum'], compressed(checksum, algorithm)))
        for flags in [0, 1, 2, 3]:
            plain = document({'unrecognizedCompressionProbe': 1, '$db': 'admin'}, flags=flags)
            cases.append(([algorithm, 'command_error', flags], compressed(plain, algorithm)))
    return cases


def compression_corrupt_payloads_pending(addresses, client):
    """Unfiltered differential probe; 119 inherited parser gaps remain open."""
    cases = corrupted_messages()
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for label, encoded in cases:
                row = {'case': label}; captures.append(row)
                actual.append(exchange(address, encoded, row))
        finally:
            observe(captures, expected is None)
        compare(actual, expected, [label for label, _ in cases]);expected = actual
    return len(cases)


def compression_malformed_transport(addresses, client):
    """Verify transport transparency; count only cross-server matching cases.

    Known uncompressed parser gaps are checked against retained exact replies
    and remain excluded from the passing API comparison count.
    """
    cases = corrupted_messages()
    known = json.loads(Path(__file__).with_name('compression_parser_gaps.json').read_text())
    expected = None
    def without_algorithm(value):
        return {**value, 'replies': [{**reply, 'compressor': None} for reply in value['replies']]}
    for address in reversed(addresses):
        rows, actual = [], []
        try:
            for label, data in cases:
                row = {'case': label, 'compressed': {}, 'plain': None}; rows.append(row)
                result = exchange(address, data, row['compressed'])
                original, size, algorithm = struct.unpack('<iiB', data[16:25])
                try:
                    payload = decompress(data[25:], algorithm, size)
                except (AssertionError, zlib.error):
                    assert result == {'closed': True, 'replies': []}, (label, result)
                    actual.append(result)
                    continue
                request_id, response_to = struct.unpack('<ii', data[4:12])
                plain = struct.pack('<iiii', len(payload)+16, request_id, response_to, original)+payload
                row['plain'] = {}
                plain_result = exchange(address, plain, row['plain'])
                assert without_algorithm(result) == plain_result, (label, result, plain_result)
                assert all(reply['compressor'] == algorithm for reply in result['replies'])
                actual.append(plain_result)
        finally:
            observe(rows, expected is None)
        if expected is not None:
            gaps = [{'case': cases[i][0], 'mako': actual[i], 'reference': expected[i]}
                    for i in range(len(cases)) if actual[i] != expected[i]]
            assert gaps == known, 'uncompressed parser gaps changed; inspect retained replies'
        expected = actual
    return len(cases) - len(known)


def compression_limits(addresses, client):
    """The decompressed message limit is independent of compressed input size."""
    cases = []
    for algorithm, offset in product([1, 2, 3], [-1, 0, 1]):
        size = MAX_MESSAGE-16+offset
        plain = struct.pack('<iiii', size+16, 1, 0, 12345)+b'\0'*size
        cases.append(([algorithm, offset], compressed(plain, algorithm)))
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            for label, encoded in cases:
                row = {'case': label};captures.append(row)
                result = exchange(address, encoded, row)
                assert result == {'closed': label[1] > 0, 'replies': []}, (label,result)
                actual.append(result)
        finally:
            observe(captures, expected is None)
        compare(actual, expected, [label for label, _ in cases]);expected=actual
    return len(cases)


def compression_operations(addresses, client):
    cases = list(product([1, 2, 3], [0, 1], [False, True], [False, True]))
    expected = None
    for address in reversed(addresses):
        captures, actual = [], []
        try:
            with client(address) as setup:
                for algorithm, flags, before, entropy in cases:
                    db=setup.compression_operations;setup.drop_database(db.name)
                    payload = random.Random(230).randbytes(8192) if entropy else b'A'*8192
                    documents = [{'_id': i, 'payload': payload, 'n': i} for i in range(12)]
                    row={'case':[algorithm,flags,before,entropy],'messages':[]};captures.append(row)
                    results=[]
                    with connection(address) as wire, wire.makefile('rb') as reader:
                        serial=0
                        def request(command, sequence=None, no_reply=False, codec=algorithm):
                            nonlocal serial
                            serial+=1
                            command={**command,'$db':db.name}
                            data=frame(BSON.encode(command),flags=flags|(2 if no_reply else 0),
                                       sequence=sequence,before=before,request_id=serial)
                            if codec is not None:data=compressed(data,codec)
                            capture={'request':data.hex(),'response':None};row['messages'].append(capture)
                            wire.sendall(data)
                            if no_reply:return None
                            reply=receive(reader);capture['response']=reply
                            assert reply is not None and reply['response_to']==serial,reply
                            assert reply['compressor']==codec and reply['flags']==flags,reply
                            encoded=bytes.fromhex(reply.pop('reply'))
                            reply['reply_sha256']=hashlib.sha256(encoded).hexdigest()
                            reply['reply_bytes']=len(encoded)
                            value=BSON(encoded).decode()
                            stable=value.copy()
                            if 'cursor' in stable:stable['cursor']={**stable['cursor'],'id':int(bool(stable['cursor']['id']))}
                            results.append(stable)
                            return value
                        assert request({'insert':'rows','ordered':True},('documents',documents))['n']==12
                        assert request({'insert':'rows'},('documents',[documents[0]]))['writeErrors'][0]['code']==11000
                        assert request({'insert':'rows','writeConcern':{'w':0}},('documents',[{'_id':100}]),True) is None
                        assert request({'count':'rows'})['n']==13
                        cursor=request({'find':'rows','filter':{'_id':{'$lt':100}},'hint':'_id_','batchSize':2})['cursor']
                        found=cursor['firstBatch'];batch=0
                        while cursor['id']:
                            # A cursor is not tied to the compressor of its first batch.
                            codec=[None,1,2,3][batch%4];batch+=1
                            cursor=request({'getMore':Int64(cursor['id']),'collection':'rows','batchSize':2},codec=codec)['cursor']
                            found+=cursor['nextBatch']
                        assert found==documents
                        assert request({'update':'rows'},('updates',[{'q':{},'u':{'$set':{'touched':True}},'multi':True}]))['nModified']==13
                        assert request({'delete':'rows'},('deletes',[{'q':{'touched':True},'limit':0}]))['n']==13
                        assert request({'count':'rows'},codec=None)['n']==0
                    actual.append(results);setup.drop_database(db.name)
        finally:
            observe(captures,expected is None)
        compare(actual,expected,cases);expected=actual
    return len(cases)


def compression_large_batches(addresses, client):
    """A maximum-size stored BSON value and response batches crossing 16 MiB."""
    empty = {'_id': 0, 'payload': b''}
    documents = [{'_id': 0, 'payload': b'A' * (16 * 1024 * 1024 - len(BSON.encode(empty)))}]
    documents += [{'_id': i, 'payload': bytes([65+i]) * (2*1024*1024)} for i in range(1, 5)]
    assert len(BSON.encode(documents[0])) == 16*1024*1024
    expected = None
    for address in reversed(addresses):
        rows, actual = [], []
        try:
            with client(address) as setup:
                for algorithm in [1, 2, 3]:
                    db=setup.compression_large_batches;setup.drop_database(db.name)
                    row={'case':algorithm,'messages':[]};rows.append(row)
                    with connection(address) as wire, wire.makefile('rb') as reader:
                        serial=0
                        def request(command, sequence=None):
                            nonlocal serial
                            serial+=1
                            data=frame(BSON.encode({**command,'$db':db.name}),sequence=sequence,request_id=serial)
                            data=compressed(data,algorithm)
                            capture={'request':data.hex(),'response':None};row['messages'].append(capture)
                            wire.sendall(data)
                            reply=receive(reader);capture['response']=reply
                            assert reply and reply['response_to']==serial and reply['compressor']==algorithm,reply
                            encoded=bytes.fromhex(reply.pop('reply'))
                            reply['reply_sha256']=hashlib.sha256(encoded).hexdigest()
                            reply['reply_bytes']=len(encoded)
                            value=BSON(encoded).decode()
                            assert value['ok']==1,value
                            return value
                        assert request({'insert':'rows'},('documents',documents))['n']==5
                        batches=[]
                        for command in [{'find':'rows','hint':'_id_','batchSize':100},
                                        {'aggregate':'rows','pipeline':[],'hint':'_id_','cursor':{'batchSize':100}}]:
                            cursor=request(command)['cursor'];found=cursor['firstBatch']
                            sizes=[len(found)]
                            while cursor['id']:
                                cursor=request({'getMore':Int64(cursor['id']),'collection':'rows','batchSize':100})['cursor']
                                sizes.append(len(cursor['nextBatch']));found+=cursor['nextBatch']
                            assert found==documents
                            assert len(sizes)>=2,sizes
                            batches.append(sizes)
                        actual.append(batches)
                    setup.drop_database(db.name)
        finally:
            observe(rows,expected is None)
        compare(actual,expected,[1,2,3]);expected=actual
    return len(actual)
