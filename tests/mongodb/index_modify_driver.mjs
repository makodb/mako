import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Decimal128, Long} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
        serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('index_modify_node');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 4}, (_, _id) => ({_id, key: _id})));
        await rows.createIndex({key: 1}, {name: 'candidate', unique: true});
        const cursor = rows.find({key: {$gte: 0}}).hint('candidate').sort({key: 1}).batchSize(1);
        assert.equal((await cursor.next())._id, 0);
        const hidden = await db.command({collMod: 'rows', index: {name: 'candidate', hidden: true}});
        assert.deepEqual(hidden, {hidden_old: false, hidden_new: true, ok: 1});
        await assert.rejects(rows.find({key: 0}).hint('candidate').toArray(), error => error.code === 2);
        assert.deepEqual((await cursor.toArray()).map(row => row._id), [1, 2, 3]);
        await assert.rejects(rows.insertOne({_id: 10, key: 0}), error => error.code === 11000);
        await assert.rejects(db.command({collMod: 'rows', index: {name: 'candidate', hidden: false, expireAfterSeconds: -1}}), error => error.code === 72);
        assert.equal((await rows.listIndexes().toArray()).find(spec => spec.name === 'candidate').hidden, true);
        const changed = await db.command({collMod: 'rows', index: {
            keyPattern: {key: 1}, hidden: false, expireAfterSeconds: Decimal128.fromString('1.5'),
        }}, {promoteLongs: false});
        assert(Long.isLong(changed.expireAfterSeconds_new));
        assert.equal(changed.expireAfterSeconds_new.toNumber(), 2);
        assert.equal(changed.hidden_old, true);
        assert.equal(changed.hidden_new, false);
        const spec = (await rows.listIndexes().toArray()).find(spec => spec.name === 'candidate');
        assert.equal(spec.hidden, undefined);
        assert.equal(spec.expireAfterSeconds, 2);
        assert.equal(spec.unique, true);
        const repeated = await db.command({collMod: 'rows', index: {name: 'candidate', hidden: false, expireAfterSeconds: 2}}, {promoteLongs: false});
        assert(Long.isLong(repeated.expireAfterSeconds_old));
        assert(Long.isLong(repeated.expireAfterSeconds_new));
        assert.equal(repeated.expireAfterSeconds_old.toNumber(), 2);
        assert.equal(repeated.expireAfterSeconds_new.toNumber(), 2);
        assert.equal(repeated.hidden_old, undefined);
        assert.deepEqual((await rows.find({key: {$gte: 0}}).hint('candidate').sort({key: 1}).toArray()).map(row => row._id), [0, 1, 2, 3]);
        await assert.rejects(db.command({collMod: 'rows', index: {name: '_id_', hidden: false}}), error => error.code === 2);
        await db.createCollection('v', {viewOn: 'rows', pipeline: []});
        await assert.rejects(db.command({collMod: 'v', index: {name: 'candidate', hidden: true}}), error => error.code === 72);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node index visibility, TTL conversion, atomic validation and cursor lifetime passed');
