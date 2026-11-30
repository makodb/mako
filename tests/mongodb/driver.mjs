import assert from 'node:assert/strict';
import { MongoClient, ServerApiVersion } from 'mongodb';

const addresses = JSON.parse(process.argv[2]);
let scenarios = 0;
for (const address of addresses) {
  for (const stable of [false, true]) {
    const options = {
      directConnection: true,
      retryWrites: false,
      serverSelectionTimeoutMS: 5000,
      maxPoolSize: 4,
      ...(stable ? { serverApi: { version: ServerApiVersion.v1, strict: true, deprecationErrors: true } } : {}),
    };
    const client = new MongoClient(`mongodb://${address}`, options);
    try {
      await client.connect();
      assert.equal((await client.db('admin').command({ ping: 1 })).ok, 1);
      const hello = await client.db('admin').command({ hello: 1 });
      assert.equal(hello.maxWireVersion, 25);
      assert.equal(hello.maxBsonObjectSize, 16 * 1024 * 1024);
      await assert.rejects(client.db('admin').command({ makoNonexistentCommand: 1 }), error => error.code === 59);
      const collection = client.db('node_compatibility').collection(stable ? 'stable' : 'plain');
      await collection.insertMany([{ _id: 'a', value: 1 }, { _id: 'b', value: 2 }, { _id: 'c', value: 3 }]);
      assert.deepEqual(await collection.findOne({ _id: 'b' }), { _id: 'b', value: 2 });
      assert.equal((await collection.find({}).batchSize(1).toArray()).length, 3);
      assert.equal((await collection.deleteOne({ _id: 'a' })).deletedCount, 1);
      scenarios++;
    } finally {
      await client.close();
    }
  }
}
console.log(JSON.stringify({ driver: 'mongodb@7.7.0', endpoints: addresses.length, scenarios }));
