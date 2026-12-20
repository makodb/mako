import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const [address, setName, cycle] = process.argv.slice(2);
const client = new MongoClient(`mongodb://${address}/?replicaSet=${setName}`, {
    monitorCommands: true, serverSelectionTimeoutMS: 15000,
});
const numbered = [];
client.on('commandStarted', event => {
    if (['insert', 'update', 'delete', 'findAndModify', 'bulkWrite'].includes(event.commandName)) {
        numbered.push([event.commandName, event.command.txnNumber != null]);
    }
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
        const old = await rows.findOneAndUpdate({_id: 2}, {$inc: {n: 2}});
        assert.equal(old.n, 21);
        const batch = await client.bulkWrite([
            {namespace: 'discovery.node', name: 'updateOne', filter: {_id: 2}, update: {$inc: {n: -2}}},
            {namespace: 'discovery.node_bulk', name: 'insertOne', document: {_id: 3, n: 8}},
        ], {verboseResults: true});
        assert.equal(batch.insertedCount, 1);
        assert.equal(batch.modifiedCount, 1);
        assert.equal((await db.collection('node_bulk').deleteOne({_id: 3})).deletedCount, 1);
        assert.deepEqual(numbered, ['insert', 'update', 'findAndModify', 'bulkWrite', 'delete'].map(k => [k, true]));
    }
    const values = await rows.find().sort({_id: 1}).batchSize(1).toArray();
    assert.deepEqual(values, [{_id: 1, n: 10}, {_id: 2, n: 21}]);
    const changes = db.collection('node_txn');
    if (cycle === 'start') {
        await changes.insertMany([{_id: 1, n: 5}, {_id: 2, n: 10}]);
        await client.withSession(async session => {
            let calls = 0;
            await session.withTransaction(async () => {
                assert.ok(++calls <= 2);
                const prior = await changes.findOne({_id: 1}, {session});
                if (calls === 1) {
                    assert.equal(prior.n, 5);
                    await changes.updateOne({_id: 1}, {$inc: {n: 2}});
                } else {
                    assert.equal(prior.n, 7);
                }
                await changes.updateOne({_id: 1}, {$inc: {n: 3}}, {session});
                await changes.insertOne({_id: 3, n: 6}, {session});
                assert.equal(await changes.findOne({_id: 3}), null);
                const inside = await changes.find({}, {session}).sort({_id: 1}).batchSize(1).toArray();
                assert.deepEqual(inside.map(r => r.n), [10, 10, 6]);
            }, {readConcern: {level: 'snapshot'}, writeConcern: {w: 'majority'}});
            assert.equal(calls, 2);
            session.startTransaction();
            assert.equal((await changes.deleteMany({}, {session})).deletedCount, 3);
            assert.equal(await changes.countDocuments({}, {session}), 0);
            await session.abortTransaction();
            assert.equal(await changes.countDocuments({}, {session}), 3);
        });
        await client.withSession({snapshot: true}, async session => {
            const first = await changes.findOne({_id: 3}, {session});
            await changes.updateOne({_id: 3}, {$inc: {n: 4}});
            assert.deepEqual(await changes.findOne({_id: 3}, {session}), first);
            const batch = await changes.find({}, {session}).sort({_id: 1}).batchSize(1).toArray();
            assert.deepEqual(batch.map(r => r.n), [10, 10, 6]);
        });
    }
    const after = await changes.find().sort({_id: 1}).toArray();
    assert.deepEqual(after.map(r => r.n), [10, 10, 10]);
    console.log(JSON.stringify({values, after}));
} finally {
    await client.close();
}
