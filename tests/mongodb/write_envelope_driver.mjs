import assert from 'node:assert/strict';
import {MongoClient, MongoBulkWriteError, MongoServerError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, maxPoolSize: 1,
    });
    await client.connect();
    const db = client.db('write_envelope_driver');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        const results = [];
        await rows.createIndex({n: 1}, {name: 'unique_n', unique: true});
        const inserted = await rows.insertMany([{_id: 1, n: 1}, {_id: 2, n: 2}], {
            bypassDocumentValidation: true, writeConcern: {w: 'majority', j: true},
        });
        assert.equal(inserted.insertedCount, 2);
        let duplicate;
        try {
            await rows.insertOne({_id: 3, n: 2});
        } catch (error) { duplicate = error; }
        assert.ok(duplicate instanceof MongoServerError);
        assert.equal(duplicate.code, 11000);
        assert.deepEqual(duplicate.keyPattern, {n: 1});
        assert.deepEqual(duplicate.keyValue, {n: 2});
        results.push(duplicate.keyPattern, duplicate.keyValue);
        let batch;
        try {
            await rows.insertMany([{_id: 4, n: 4}, {_id: 5, n: 2}, {_id: 6, n: 6}], {
                ordered: false, writeConcern: {w: 1, fsync: true},
            });
        } catch (error) { batch = error; }
        assert.ok(batch instanceof MongoBulkWriteError);
        assert.equal(batch.insertedCount, 2);
        assert.equal(batch.writeErrors[0].index, 1);
        results.push(batch.insertedCount, batch.writeErrors[0].code);
        const unacknowledged = {writeConcern: {w: 0}};
        assert.equal((await rows.insertOne({_id: 7, n: 7}, unacknowledged)).acknowledged, false);
        assert.equal((await rows.updateOne({_id: 7}, {$set: {n: 8}}, unacknowledged)).acknowledged, false);
        assert.equal((await rows.deleteOne({_id: 6}, unacknowledged)).acknowledged, false);
        assert.equal((await rows.findOne({_id: 7})).n, 8);
        assert.equal(await rows.findOne({_id: 6}), null);
        const suppressed = await db.command({update: 'rows', ordered: false,
            updates: [{q: {_id: 1}, u: {$set: {n: 2}}}, {q: {_id: 4}, u: {$inc: {n: 10}}}],
            writeConcern: {w: 0}});
        assert.equal(suppressed.ok, 1);
        assert.equal((await rows.findOne({_id: 4})).n, 14);
        results.push(await rows.find().sort({_id: 1}).toArray());
        observed.push(results);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node write concern, bypass validation, duplicate metadata and unacknowledged writes passed');
