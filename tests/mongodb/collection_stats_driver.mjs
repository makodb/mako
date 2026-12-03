import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('collection_stats_node');
    try {
        await db.dropDatabase();
        const missing = await db.command({collStats: 'rows'});
        assert.equal(missing.nindexes, 0);
        assert.equal(missing.capped, undefined);
        await db.collection('rows').insertMany([{_id: 1, n: 2}, {_id: 2, n: 3, text: 'λ'}]);
        await db.collection('rows').createIndex({n: 1});
        const stats = await db.command({collStats: 'rows', scale: 3, numericOnly: true});
        assert.equal(stats.count, 2);
        assert.equal(stats.nindexes, 2);
        assert.equal(stats.size, 18);
        assert.equal(stats.avgObjSize, 27);
        assert.deepEqual(Object.keys(stats.indexSizes), ['_id_', 'n_1']);
        assert.ok(stats.totalSize >= stats.storageSize + stats.totalIndexSize);
        assert.ok(stats.totalSize <= stats.storageSize + stats.totalIndexSize + 1);
        assert.deepEqual(stats.indexBuilds, []);
        let failure;
        try { await db.command({collStats: 'rows', apiVersion: '1', apiStrict: true}); }
        catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 323);
        const alias = await db.command({collstats: 'rows'});
        await db.collection('rows').deleteOne({_id: 2});
        const after = await db.command({collStats: 'rows'});
        assert.equal(after.count, 1);
        assert.equal(after.size, 21);
        observations.push([stats.count, stats.nindexes, stats.size, stats.avgObjSize,
            alias.size, after.size, failure.message]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node collStats logical counts, scaling, indexes, alias and API strict validation passed');
