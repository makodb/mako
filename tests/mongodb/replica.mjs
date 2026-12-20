import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const [address, setName, cycle] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${address}/?replicaSet=${setName}`, {
    retryWrites: false, serverSelectionTimeoutMS: 15000,
});
try {
    await client.connect();
    const admin = client.db('admin');
    const hello = await admin.command({hello: 1});
    assert.equal(hello.primary, address);
    assert.equal(hello.setName, setName);
    assert.equal(hello.isWritablePrimary, true);
    assert.deepEqual(hello.hosts, [address]);
    const db = client.db('discovery');
    const rows = db.collection('node');
    if (cycle === 'start') {
        const result = await rows.insertMany([{_id: 1, n: 10}, {_id: 2, n: 20}]);
        assert.equal(result.insertedCount, 2);
        assert.equal((await rows.updateOne({_id: 2}, {$inc: {n: 1}})).modifiedCount, 1);
    }
    const values = await rows.find().sort({_id: 1}).batchSize(1).toArray();
    assert.deepEqual(values, [{_id: 1, n: 10}, {_id: 2, n: 21}]);
    console.log(JSON.stringify(values));
} finally {
    await client.close();
}
