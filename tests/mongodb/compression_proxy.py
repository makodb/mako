"""Transparent test proxy retaining the frames exchanged by official drivers."""
import hashlib
import socket
import struct
import threading
from bson import BSON
from compression_wire import MAX_MESSAGE, decompress


class Proxy:
    def __init__(self, address):
        host, port = address.rsplit(':', 1)
        self.destination = (host, int(port))
        self.stop = threading.Event()
        self.lock = threading.Lock()
        self.frames, self.errors, self.streams, self.workers = [], [], [], []
        self.listener = socket.socket()
        self.listener.bind(('127.0.0.1', 0))
        self.listener.listen()
        self.listener.settimeout(.2)
        self.address = '127.0.0.1:' + str(self.listener.getsockname()[1])
        self.acceptor = threading.Thread(target=self.accept, daemon=True)

    def __enter__(self):
        self.acceptor.start()
        return self

    def __exit__(self, kind, value, traceback):
        self.stop.set()
        self.listener.close()
        self.acceptor.join(5)
        for stream in self.streams:
            try:
                stream.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
            stream.close()
        for worker in self.workers:
            worker.join(5)
        assert not self.acceptor.is_alive() and not any(worker.is_alive() for worker in self.workers)
        if kind is None:
            assert not self.errors, self.errors

    def accept(self):
        while not self.stop.is_set():
            try:
                incoming, _ = self.listener.accept()
            except socket.timeout:
                continue
            except OSError:
                if self.stop.is_set():
                    return
                raise
            try:
                outgoing = socket.create_connection(self.destination, timeout=10)
                outgoing.settimeout(None)
                with self.lock:
                    number = len(self.streams) // 2
                    self.streams.extend([incoming, outgoing])
                for source, target, direction in [(incoming, outgoing, 'request'), (outgoing, incoming, 'response')]:
                    worker = threading.Thread(target=self.relay, args=(source, target, direction, number), daemon=True)
                    self.workers.append(worker)
                    worker.start()
            except BaseException as error:
                self.errors.append(repr(error)); incoming.close()
                return

    @staticmethod
    def exact(stream, size):
        result = bytearray()
        while len(result) < size:
            chunk = stream.recv(size-len(result))
            if not chunk:
                if result:
                    raise EOFError('driver closed within a frame')
                return None
            result.extend(chunk)
        return bytes(result)

    def relay(self, source, target, direction, connection):
        try:
            while not self.stop.is_set():
                header = self.exact(source, 16)
                if header is None:
                    break
                size, _, _, opcode = struct.unpack('<iiii', header)
                assert 16 <= size <= MAX_MESSAGE, size
                body = self.exact(source, size-16)
                assert body is not None
                frame = header+body
                algorithm, original = None, opcode
                if opcode == 2012:
                    original, length, algorithm = struct.unpack('<iiB', body[:9])
                    body = decompress(body[9:], algorithm, length)
                name, flags = None, None
                if original == 2013:
                    flags = struct.unpack('<I', body[:4])[0]
                    if body[4] == 0:
                        length = struct.unpack('<i', body[5:9])[0]
                        value = BSON(body[5:5+length]).decode()
                        name = next(iter(value), None)
                row = {'connection': connection, 'direction': direction, 'opcode': opcode,
                       'original_opcode': original, 'compressor': algorithm, 'flags': flags,
                       'command': name, 'bytes': size, 'sha256': hashlib.sha256(frame).hexdigest(),
                       'frame': frame.hex()}
                with self.lock:
                    self.frames.append(row)
                target.sendall(frame)
        except (ConnectionResetError, BrokenPipeError):
            pass
        except BaseException as error:
            if not self.stop.is_set():
                with self.lock:
                    self.errors.append(repr(error))
        finally:
            try:
                target.shutdown(socket.SHUT_WR)
            except OSError:
                pass
