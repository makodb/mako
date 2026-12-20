import assert from 'node:assert/strict';
import { MongoClient } from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    const db = client.db('timeseries_node');
    const admin = client.db('admin');
    const stats = async () => (await admin.command({serverStatus: 1, none: true, catalogStats: 1})).catalogStats;
    const catalog = name => db.listCollections({name}, {batchSize: 1}).next();
    const bucket = 'system.buckets.meter';
    const time = {timeField: 'at', metaField: 'sensor'};
    const index = {sensor: 1, at: 1};
    try {
        await db.dropDatabase();
        const before = await stats();
        const meter = await db.createCollection('meter', {timeseries: time, expireAfterSeconds: 86400});
        const during = await stats();
        assert.equal(during.timeseries, before.timeseries + 1);
        for (const field of ['views', 'collections', 'clustered']) assert.equal(during[field], before[field]);
        const logical = await catalog('meter');
        assert.equal(logical.type, 'timeseries');
        assert.deepEqual(logical.info, {readOnly: false});
        assert.deepEqual(await meter.options(), {
            expireAfterSeconds: 86400,
            timeseries: {...time, granularity: 'seconds', bucketMaxSpanSeconds: 3600},
        });
        const physical = await catalog(bucket);
        assert.equal(physical.type, 'collection');
        assert.equal(physical.options.clusteredIndex, true);
        assert.equal(physical.info.uuid.sub_type, 4);
        const initial = await meter.listIndexes({batchSize: 1}).toArray();
        assert.deepEqual(initial, [{v: 2, key: index, name: 'sensor_1_at_1'}]);
        const [usage] = await meter.aggregate([{$indexStats: {}}]).toArray();
        assert.deepEqual(usage.key, index);
        assert.deepEqual(usage.spec, initial[0]);
        assert.ok(usage.accesses.since instanceof Date);
        for (const extra of [{}, {metadata: true}, {full: true}]) {
            const report = await db.command({validate: 'meter', ...extra});
            assert.equal(report.ns, db.databaseName + '.' + bucket);
            assert.deepEqual(report.uuid, physical.info.uuid);
            assert.equal(report.valid, true);
            assert.deepEqual(report.errors, []);
            if (!extra.metadata) assert.deepEqual(report.keysPerIndex, {sensor_1_at_1: 0});
        }
        const estimate = await db.command({compact: 'meter', dryRun: true});
        assert.ok(estimate.estimatedBytesFreed >= 0);
        await assert.rejects(db.command({dataSize: db.databaseName + '.meter'}), error =>
            error.code === 166 && error.message.includes('lock for timeseries'));
        const change = opts => db.command({collMod: 'meter', ...opts});
        await change({timeseries: {granularity: 'minutes'}});
        await assert.rejects(change({timeseries: {granularity: 'seconds'}}), error => error.code === 72);
        await change({expireAfterSeconds: 'off'});
        const modified = await meter.options();
        assert.equal(modified.expireAfterSeconds, undefined);
        assert.equal(modified.timeseries.bucketMaxSpanSeconds, 86400);
        assert.deepEqual((await catalog(bucket)).info.uuid, physical.info.uuid);
        const views = await db.collection('system.views').find({_id: db.databaseName + '.meter'}).toArray();
        assert.equal(views.length, 1);
        assert.equal(views[0].pipeline[0].$_internalUnpackBucket.bucketMaxSpanSeconds, 86400);
        assert.equal(await meter.drop(), true);
        assert.equal(await catalog('meter'), null);
        assert.equal(await catalog(bucket), null);
        const failed = await db.command({insert: bucket, documents: [{n: 1}]});
        assert.equal(failed.writeErrors[0].code, 20);
        await assert.rejects(db.collection(bucket).createIndex({n: 1}), error => {
            assert.equal(error.originalError?.code, 20);
            assert.equal(error.originalError.codeName, 'IllegalOperation');
            assert.equal(error.originalError.message,
                'Creation of a timeseries bucket collection without timeseries options is not allowed');
            return true;
        });
        assert.equal(await catalog(bucket), null);
        assert.equal((await stats()).timeseries, before.timeseries);
        results.push([logical, initial, modified, views]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node time-series catalogs, indexes, granularity changes, expiration and drop passed');
