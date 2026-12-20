import assert from 'node:assert/strict';
import {Long, MongoClient, MongoServerError} from 'mongodb';

function checkLatency(stats) {
    assert.deepEqual(Object.keys(stats), ['commands', 'reads', 'writes', 'transactions']);
    return Object.values(stats).map(({histogram, latency, ops, queryableEncryptionLatencyMicros}) => {
        assert.ok(Long.isLong(latency) && !latency.isNegative());
        assert.ok(Long.isLong(ops) && !ops.isNegative());
        assert.ok(Long.isLong(queryableEncryptionLatencyMicros) && queryableEncryptionLatencyMicros.isZero());
        let events = 0, previous = 0;
        for (const {micros, count} of histogram) {
            assert.ok(Long.isLong(micros) && micros.toNumber() > previous);
            assert.ok(Long.isLong(count) && count.toNumber() > 0);
            previous = micros.toNumber();
            events += count.toNumber();
        }
        assert.equal(events, ops.toNumber());
        return events;
    });
}

async function counters(db, name, series) {
    const rows = await db.createCollection(name, series ? {timeseries: {timeField: 'at'}} : {});
    await rows.insertMany([0, 1, 2, 3].map(n => ({_id: n, at: new Date(1735689600000 + n), n})));
    const stats = {$collStats: {latencyStats: {histograms: true}, queryExecStats: {}}};
    const read = async () => {
        const [row] = await rows.aggregate([stats], {promoteLongs: false}).toArray();
        assert.equal(row.ns, db.databaseName + '.' + name);
        const scans = row.queryExecStats.collectionScans;
        assert.ok(Long.isLong(scans.total) && scans.total.equals(scans.nonTailable));
        return [scans.total.toNumber(), ...checkLatency(row.latencyStats)];
    };
    const before = await read();
    assert.equal(before[0], 0);
    assert.equal(before[3], 1);
    assert.equal((await rows.find({n: {$gte: 0}}).batchSize(1).toArray()).length, 4);
    const after = await read();
    assert.equal(after[0], 1);
    assert.ok(after[2] > before[2]);
    const [projected] = await rows.aggregate([stats, {$replaceWith: {name: '$ns'}}]).toArray();
    assert.equal(projected.name, db.databaseName + '.' + (series ? 'system.buckets.' : '') + name);
    const [compact] = await rows.aggregate([{$collStats: {latencyStats: {}}}]).toArray();
    assert.equal(compact.latencyStats.reads.histogram, undefined);
    if (!series) {
        const plan = await rows.aggregate([{$collStats: {count: {}, queryExecStats: {},
            latencyStats: {histograms: false}, storageStats: {}}}]).explain('queryPlanner');
        const source = plan.stages[0].$collStats;
        assert.deepEqual(Object.keys(source), ['latencyStats', 'storageStats', 'count', 'queryExecStats']);
        assert.deepEqual(source.latencyStats, {histograms: false});
        assert.deepEqual(source.queryExecStats, {});
    }
    return [before, after];
}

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
            alias.size, after.size, failure.message, await counters(db, 'plain', false),
            await counters(db, 'sensors', true)]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node collStats counts, scaling, indexes, latency histograms, scans and API validation passed');
