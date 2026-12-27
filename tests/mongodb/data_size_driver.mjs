import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('data_size_node');
    try {
        await db.dropDatabase();
        const ns = `${db.databaseName}.rows`;
        const missing = await db.command({dataSize: ns});
        assert.equal(missing.size, 0);
        assert.equal(missing.estimate, undefined);
        await db.collection('rows').insertMany([{_id: 1, n: 1}, {_id: 2, n: 2, s: 'λ'}, {_id: 3, n: 3}]);
        await db.collection('rows').createIndex({n: 1});
        const exact = await client.db('admin').command({dataSize: ns, min: {n: 1}, max: {n: 3}});
        const estimated = await db.command({dataSize: ns, min: {n: 1}, max: {n: 3}, estimate: true});
        const all = await db.command({datasize: ns, estimate: true, maxObjects: 1});
        assert.equal(exact.numObjects, 2);
        assert.equal(exact.size, 52);
        assert.equal(estimated.size, 48);
        assert.equal(all.size, 73);
        assert.equal(all.numObjects, 3);
        assert.equal(all.maxReached, undefined);
        const limited = await db.command({dataSize: ns, min: {_id: 1}, max: {_id: 4}, maxObjects: 1});
        assert.equal(limited.numObjects, 2);
        assert.equal(limited.maxReached, true);
        let failure;
        try { await db.command({dataSize: ns, apiVersion: '1', apiStrict: true}); }
        catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 323);
        observations.push([exact.size, exact.numObjects, estimated.size, all.size, limited.size, failure.message]);
    } finally { await db.dropDatabase(); await client.close(); }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node dataSize ranges, estimates, limits, namespace routing and API validation passed');
