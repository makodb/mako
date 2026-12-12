import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1},
    });
    await client.connect();
    const db = client.db('index_partial_node');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 1, k: 1, m: 1, enabled: false},
            {_id: 2, k: 1, m: 1, enabled: true},
            {_id: 3, k: [1, 2], m: [1, 2], enabled: false},
        ]);
        await rows.createIndex({k: 1, m: 1}, {
            name: 'members', unique: true, partialFilterExpression: {enabled: true},
        });
        const members = async () => (await rows.find({}).hint('members').sort({_id: 1}).toArray()).map(row => row._id);
        assert.deepEqual(await members(), [2]);
        assert.equal(await rows.countDocuments({}), 3);
        assert.equal(await rows.countDocuments({}, {hint: 'members'}), 1);
        await assert.rejects(rows.updateOne({_id: 1}, {$set: {enabled: true}}), error => error.code === 11000);
        assert.equal((await rows.findOne({_id: 1})).enabled, false);
        await rows.updateOne({_id: 2}, {$set: {enabled: false}});
        await rows.updateOne({_id: 1}, {$set: {enabled: true}});
        assert.deepEqual(await members(), [1]);
        await rows.insertOne({_id: 4, k: 1, m: 1, enabled: false});
        await assert.rejects(rows.replaceOne({_id: 4}, {k: 1, m: 1, enabled: true}), error => error.code === 11000);
        assert.equal((await rows.findOne({_id: 4})).enabled, false);
        await rows.replaceOne({_id: 1}, {k: 9, m: 9, enabled: false});
        await rows.updateOne({_id: 4}, {$set: {enabled: true}});
        assert.deepEqual(await members(), [4]);
        const spec = (await rows.listIndexes().toArray()).find(index => index.name === 'members');
        assert.deepEqual(spec.partialFilterExpression, {enabled: true});
        assert.equal(spec.unique, true);
        await rows.deleteMany({enabled: false}, {hint: 'members'});
        assert.equal(await rows.countDocuments({}), 4);
        await rows.deleteOne({_id: 4});
        assert.deepEqual(await members(), []);
        assert.equal(await rows.countDocuments({}), 3);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node partial-index builds, uniqueness, membership changes and hinted reads passed');
