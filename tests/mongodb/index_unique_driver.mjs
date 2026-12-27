import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Double} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1},
    });
    await client.connect();
    const db = client.db('index_unique_node');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, key: 0}, {_id: 2, key: 0}, {_id: 3, key: 3}]);
        await rows.createIndex({key: 1}, {name: 'candidate'});
        const change = index => db.command({collMod: 'rows', index: {name: 'candidate', ...index}});
        await assert.rejects(db.command({collMod: 'rows', index: {name: 'candidate', prepareUnique: true}, apiStrict: true}), error => error.code === 323);
        const cursor = rows.find({}).hint('candidate').batchSize(1);
        assert.equal((await cursor.next())._id, 1);
        assert.deepEqual(await change({prepareUnique: true}), {prepareUnique_old: false, prepareUnique_new: true, ok: 1});
        assert.deepEqual((await cursor.toArray()).map(row => row._id), [2, 3]);
        await assert.rejects(rows.insertOne({_id: 4, key: 0}), error => error.code === 11000);
        assert.equal((await rows.updateOne({_id: 1}, {$set: {payload: 1}})).modifiedCount, 1);
        await assert.rejects(rows.updateOne({_id: 1}, {$set: {key: new Double(0), payload: 2}}), error => error.code === 11000);
        assert.equal((await rows.findOne({_id: 1})).payload, 1);
        await assert.rejects(db.command({collMod: 'rows', index: {name: 'candidate', unique: true}, dryRun: true}), error => {
            assert.equal(error.code, 359);
            assert.deepEqual(error.errorResponse.violations, [{ids: [1, 2]}]);
            return true;
        });
        await rows.deleteOne({_id: 2});
        assert.deepEqual(await db.command({collMod: 'rows', index: {name: 'candidate', unique: true}, dryRun: true}), {ok: 1});
        let spec = (await rows.listIndexes().toArray()).find(index => index.name === 'candidate');
        assert.equal(spec.prepareUnique, true);
        assert.equal(spec.unique, undefined);
        assert.deepEqual(await change({unique: true}), {unique_new: true, ok: 1});
        spec = (await rows.listIndexes().toArray()).find(index => index.name === 'candidate');
        assert.equal(spec.unique, true);
        assert.equal(spec.prepareUnique, undefined);
        await assert.rejects(rows.insertOne({_id: 4, key: 0}), error => error.code === 11000);
        assert.deepEqual(await change({forceNonUnique: true}), {forceNonUnique_new: true, ok: 1});
        await rows.insertOne({_id: 4, key: 0});
        await rows.dropIndex('candidate');
        await db.command({createIndexes: 'rows', indexes: [{key: {key: 1}, name: 'prepared', prepareUnique: true}]});
        await assert.rejects(rows.insertOne({_id: 5, key: 0}), error => error.code === 11000);
        await db.command({collMod: 'rows', index: {name: 'prepared', prepareUnique: false}});
        await rows.insertOne({_id: 5, key: 0});
        assert.equal(await rows.countDocuments({key: 0}), 3);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node unique preparation, conversion, dry runs, duplicate admission and cursor lifetime passed');
