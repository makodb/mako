import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, maxPoolSize: 1,
    });
    await client.connect();
    const db = client.db('shared_concern_driver');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, n: 1}, {_id: 2, n: 2}]);
        await rows.createIndex({n: 1}, {name: 'unique_n', unique: true});
        const result = [];
        const changed = await rows.findOneAndUpdate({_id: 1}, {$inc: {n: 10}}, {
            returnDocument: 'after', includeResultMetadata: true,
            writeConcern: {w: 'majority', j: true, wtimeoutMS: 1},
        });
        assert.equal(changed.value.n, 11);
        result.push(changed.value, changed.lastErrorObject);
        const bulk = await client.bulkWrite([
            {namespace: `${db.databaseName}.rows`, name: 'updateOne', filter: {_id: 1}, update: {$inc: {n: 1}}},
            {namespace: `${db.databaseName}.rows`, name: 'updateOne', filter: {_id: 2}, update: {$inc: {n: 1}}},
        ], {writeConcern: {w: 'majority', j: true, wtimeoutMS: 1}, verboseResults: true});
        assert.equal(bulk.matchedCount, 2);
        assert.equal(bulk.modifiedCount, 2);
        result.push(bulk.matchedCount, bulk.modifiedCount);
        const raw = await client.db('admin').command({bulkWrite: 1,
            nsInfo: [{ns: `${db.databaseName}.rows`}], errorsOnly: false,
            ops: [{update: 0, filter: {_id: 1}, updateMods: {$inc: {n: 1}}}],
            writeConcern: {w: 1, fsync: true, provenance: 'clientSupplied'}});
        assert.equal(raw.nModified, 1);
        assert.equal(raw.cursor.firstBatch[0].nModified, 1);
        result.push(raw.nModified);
        let failure;
        try {
            await rows.findOneAndUpdate({_id: 1}, {$inc: {n: 1}}, {writeConcern: {w: 2}});
        } catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 2);
        result.push(failure.message);
        const provenance = await db.command({findAndModify: 'rows', query: {_id: 1},
            update: {$inc: {n: 1}}, new: true,
            writeConcern: {w: 'majority', provenance: 'implicitDefault'}});
        assert.equal(provenance.value.n, 14);
        result.push(provenance.value, await rows.find().sort({_id: 1}).toArray());
        observed.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node shared write concerns, provenance and findAndModify/client bulkWrite acknowledgments passed');
