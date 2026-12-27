import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: false, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('view_node');
    try {
        await db.dropDatabase();
        const base = db.collection('base');
        await base.insertMany(Array.from({length: 4}, (_, _id) => ({_id, key: _id})));
        const pipeline = [{$match: {key: {$gte: 1}}}];
        const view = await db.createCollection('v', {viewOn: 'base', pipeline});
        const nested = await db.createCollection('nested', {viewOn: 'v', pipeline: [{$match: {key: {$gte: 2}}}]});
        const info = await db.listCollections({name: 'v'}).next();
        assert.equal(info.type, 'view');
        assert.deepEqual(info.options, {viewOn: 'base', pipeline});
        assert.deepEqual(info.info, {readOnly: true});
        assert.deepEqual(await view.find().sort({_id: 1}).toArray(), [1, 2, 3].map(_id => ({_id, key: _id})));
        assert.equal(await view.countDocuments(), 3);
        assert.equal(await view.estimatedDocumentCount(), 3);
        assert.deepEqual((await view.distinct('key')).sort(), [1, 2, 3]);
        const strictClient = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict: true},
        });
        try {
            const strictView = strictClient.db(db.databaseName).collection('v');
            assert.equal((await strictView.find().toArray()).length, 3);
            await assert.rejects(strictView.distinct('key'), error => error.code === 323);
        } finally {
            await strictClient.close();
        }
        assert.deepEqual(await nested.find().sort({_id: 1}).toArray(), [2, 3].map(_id => ({_id, key: _id})));
        const joined = await base.aggregate([
            {$lookup: {from: 'nested', localField: 'key', foreignField: 'key', as: 'matches'}},
            {$sort: {_id: 1}},
        ]).toArray();
        assert.deepEqual(joined.map(row => row.matches.map(value => value._id)), [[], [], [2], [3]]);
        await assert.rejects(view.insertOne({_id: 10}), error => error.code === 166);
        await assert.rejects(view.updateMany({}, {$set: {changed: true}}), error => error.code === 166);
        await assert.rejects(view.deleteMany({}), error => error.code === 166);
        await assert.rejects(view.createIndex({key: 1}), error => error.code === 166);
        await assert.rejects(db.command({collMod: 'v', viewOn: 'nested'}), error => error.code === 5);
        const cursor = view.find().sort({_id: 1}).batchSize(1);
        const first = await cursor.next();
        assert.equal(first._id, 1);
        await db.command({collMod: 'v', pipeline: [{$match: {key: {$gte: 3}}}]});
        assert.deepEqual((await cursor.toArray()).map(row => row._id), [2, 3]);
        assert.deepEqual((await view.find().toArray()).map(row => row._id), [3]);
        assert.deepEqual((await nested.find().toArray()).map(row => row._id), [3]);
        assert.equal(await base.countDocuments(), 4);
        await nested.drop();
        await view.drop();
        assert.equal(await db.listCollections({type: 'view'}).hasNext(), false);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node view metadata, reads, lookups, read-only writes and cursor lifetime passed');
