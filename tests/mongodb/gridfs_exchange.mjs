import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import { buffer } from 'node:stream/consumers';
import { GridFSBucket, MongoClient, ServerApiVersion } from 'mongodb';

const [address, lengths, strict] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${address}`, {
  directConnection: true,
  retryWrites: false,
  serverSelectionTimeoutMS: 10000,
  ...(JSON.parse(strict) ? { serverApi: { version: ServerApiVersion.v1, strict: true } } : {}),
});
try {
  await client.connect();
  const bucket = new GridFSBucket(client.db('gridfs_exchange'), { chunkSizeBytes: 997 });
  for (const length of JSON.parse(lengths)) {
    const input = `py-${length}`;
    const expected = Buffer.from(Array.from({ length }, (_, i) => (37 * i + 11) % 256));
    const file = await bucket.find({ _id: input }).next();
    assert.deepEqual(file.metadata, { writer: 'python', size: length });
    assert.equal(file.chunkSize, 1024);
    const checksum = () => client.db('gridfs_exchange').command({ filemd5: input });
    if (JSON.parse(strict)) {
      await assert.rejects(checksum(), error => error.code === 323);
    } else {
      assert.deepEqual(await checksum(), {
        numChunks: Math.ceil(length / 1024), md5: createHash('md5').update(expected).digest('hex'), ok: 1,
      });
    }
    assert.deepEqual(await buffer(bucket.openDownloadStream(input)), expected);
    if (length > 1024) {
      const end = Math.min(1051, length);
      const range = bucket.openDownloadStreamByName(file.filename, { start: 1017, end });
      assert.deepEqual(await buffer(range), expected.subarray(1017, end));
    }
    await bucket.delete(input);
    const output = `js-${length}`;
    const stream = bucket.openUploadStreamWithId(output, `reply-${length}`, {
      metadata: { writer: 'node', size: length },
    });
    const finished = once(stream, 'finish');
    stream.end(expected.reverse());
    await finished;
    await bucket.rename(output, `renamed-${length}`);
  }
} finally {
  await client.close();
}
