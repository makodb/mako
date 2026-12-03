import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observed = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('ddl_concern_driver');
    const writeConcern = {w: 'majority', j: true, wtimeoutMS: 1};
    try {
        await db.dropDatabase({writeConcern});
        const rows = await db.createCollection('rows', {writeConcern});
        await rows.insertOne({_id: 1, n: 4});
        await rows.createIndex({n: 1}, {name: 'n_1', writeConcern});
        const before = (await rows.listIndexes().toArray()).map(index => index.name);
        assert.deepEqual(before, ['_id_', 'n_1']);
        await rows.dropIndex('n_1', {writeConcern});
        const renamed = await client.db('admin').command({renameCollection: `${db.databaseName}.rows`,
            to: `${db.databaseName}.moved`, writeConcern: {w: 'majority', provenance: 'clientSupplied'}});
        assert.equal(renamed.ok, 1);
        let failure;
        try { await db.collection('moved').drop({writeConcern: {w: 2}}); }
        catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 2);
        const preserved = await db.collection('moved').find().toArray();
        assert.deepEqual(preserved, [{_id: 1, n: 4}]);
        await db.collection('moved').drop({writeConcern});
        observed.push([before, preserved, failure.message, await db.listCollections({}, {nameOnly: true}).toArray()]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observed[0], observed[1]);
console.log('Node collection/index write concerns, rename provenance and failed-drop preservation passed');
