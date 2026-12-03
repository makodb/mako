import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('database_stats_node');
    try {
        await db.dropDatabase();
        await db.createCollection('empty');
        await db.collection('rows').insertMany([{_id: 1, n: 2}, {_id: 2, n: 3}]);
        await db.collection('rows').createIndex({n: 1});
        const stats = await db.command({dbStats: 1, scale: 1024, freeStorage: true});
        const helper = await db.stats({scale: 1024});
        assert.equal(helper.dataSize, stats.dataSize);
        assert.equal(helper.objects, stats.objects);
        assert.equal(stats.collections, 2);
        assert.equal(stats.objects, 2);
        assert.equal(stats.indexes, 3);
        assert.equal(stats.dataSize, 42 / 1024);
        assert.equal(stats.avgObjSize, 21);
        assert.equal(stats.totalSize, stats.storageSize + stats.indexSize);
        assert.ok(stats.fsTotalSize > 0 && stats.fsUsedSize <= stats.fsTotalSize);
        let failure;
        try { await db.command({dbStats: 1, apiVersion: '1', apiStrict: true}); }
        catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 323);
        const alias = await db.command({dbstats: 1});
        assert.equal(alias.objects, 2);
        await db.collection('rows').deleteOne({_id: 2});
        const after = await db.command({dbStats: 1});
        assert.equal(after.objects, 1);
        assert.equal(after.dataSize, 21);
        observations.push([stats.collections, stats.objects, stats.indexes, stats.dataSize,
            stats.avgObjSize, alias.dataSize, after.dataSize, failure.message]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node dbStats logical totals, scaling, alias and API strict validation passed');
