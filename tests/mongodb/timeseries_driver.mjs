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
        const instant = seconds => new Date(Date.UTC(2025, 1, 15, 0, 0, seconds));
        const sample = (i, sensor, seconds) => ({_id: i, at: instant(seconds), sensor, n: i * 4});
        const docs = [sample(1, 'alpha', 5), sample(2, 'beta', 9), sample(3, 'alpha', 3)];
        assert.equal((await meter.insertMany(docs)).insertedCount, 3);
        const late = sample(1, 'alpha', 1);
        await meter.insertOne(late);
        assert.equal(await meter.countDocuments(), 4);
        const ordered = await meter.find({sensor: 'ALPHA'}, {collation: {locale: 'en', strength: 1}})
            .sort({at: 1}).hint(index).batchSize(1).toArray();
        assert.deepEqual(ordered, [late, docs[2], docs[0]]);
        assert.deepEqual(await meter.distinct('sensor', {n: 8}), ['beta']);
        const summary = await meter.aggregate([
            {$group: {_id: '$sensor', total: {$sum: '$n'}, size: {$sum: 1}}}, {$sort: {_id: 1}},
        ], {batchSize: 1}).toArray();
        assert.deepEqual(summary, [{_id: 'alpha', total: 20, size: 3}, {_id: 'beta', total: 8, size: 1}]);
        const raw = await db.collection(bucket).find().sort({meta: 1}).toArray();
        assert.equal(raw.length, 2);
        assert.deepEqual(raw.map(b => b.control.version), [3, 2]);
        assert.deepEqual(raw.map(b => b.control.count), [3, 1]);
        for (const b of raw) {
            assert.equal(b.control.min.at.getTime(), instant(0).getTime());
            assert.ok(Object.values(b.data).every(column => column.sub_type === 7));
        }
        const report = await db.command({validate: 'meter', full: true});
        assert.equal(report.valid, true);
        assert.deepEqual(report.keysPerIndex, {sensor_1_at_1: 2});
        const secondary = {n: -1, at: 1};
        assert.equal(await meter.createIndex(secondary, {name: 'measure'}), 'measure');
        const indexes = await meter.listIndexes({batchSize: 1}).toArray();
        assert.deepEqual(indexes[1], {v: 2, key: secondary, name: 'measure'});
        const onDisk = async () => (await db.collection(bucket).listIndexes().toArray())
            .find(spec => spec.name === 'measure');
        assert.deepEqual((await onDisk()).key, {
            'control.max.n': -1, 'control.min.n': -1, 'control.min.at': 1, 'control.max.at': 1,
        });
        for (const hint of ['measure', secondary]) {
            const selected = await meter.find({n: {$gte: 8}}).hint(hint).sort({n: 1}).batchSize(1).toArray();
            assert.deepEqual(selected, [docs[1], docs[2]]);
        }
        await change({index: {keyPattern: secondary, hidden: true}});
        assert.equal((await onDisk()).hidden, true);
        await change({index: {name: 'measure', hidden: false}});
        assert.equal((await onDisk()).hidden, undefined);
        await meter.dropIndex('measure');
        assert.deepEqual(await meter.listIndexes().toArray(), initial);
        const partial = await db.command({insert: 'meter', ordered: false, documents: [
            {at: instant(13)}, {at: 1}, {at: instant(21), _id: [3]}, {sensor: 'alpha'},
        ]});
        assert.equal(partial.n, 2);
        assert.deepEqual(partial.writeErrors.map(e => [e.index, e.code]), [[1, 2], [3, 2]]);
        assert.equal(await meter.countDocuments({_id: {$exists: false}}), 1);
        const renamed = await meter.updateMany({sensor: 'alpha'}, {$set: {sensor: 'east'}});
        assert.deepEqual([renamed.matchedCount, renamed.modifiedCount], [3, 3]);
        const repeated = await meter.updateMany({sensor: 'east'}, {$set: {sensor: 'east'}});
        assert.deepEqual([repeated.matchedCount, repeated.modifiedCount], [3, 0]);
        await assert.rejects(meter.updateOne({sensor: 'east'}, {$set: {sensor: 'west'}}),
            error => error.code === 72);
        const removed = await meter.findOneAndDelete({at: instant(3)}, {projection: {sensor: 1, n: 1}});
        assert.deepEqual(removed, {_id: 3, sensor: 'east', n: 12});
        assert.equal((await meter.deleteOne({_id: 1, sensor: 'east'})).deletedCount, 1);
        const batch = await meter.bulkWrite([
            {insertOne: {document: sample(7, 'east', 35)}},
            {updateMany: {filter: {sensor: 'east'}, update: {$set: {sensor: 'north'}}}},
            {deleteMany: {filter: {sensor: 'beta'}}},
        ]);
        assert.deepEqual([batch.insertedCount, batch.matchedCount, batch.modifiedCount, batch.deletedCount],
            [1, 2, 2, 1]);
        assert.equal((await meter.deleteMany({sensor: {$exists: false}})).deletedCount, 2);
        assert.equal(await meter.countDocuments({sensor: 'north'}), 2);
        assert.equal((await meter.deleteMany({})).deletedCount, 2);
        assert.equal(await db.collection(bucket).countDocuments(), 0);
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
        const locations = await db.createCollection('locations', {timeseries: {timeField: 'at'}});
        const point = x => ({type: 'Point', coordinates: [x, 0]});
        const place = (i, x) => ({_id: i, at: instant(i), p: point(x)});
        const sphere = await locations.createIndex({p: '2dsphere'}, {name: 'earth'});
        await locations.insertMany([place(1, 2), place(3, 0), place(4, 4)]);
        await locations.insertOne(place(2, -1));
        const locationStats = await db.command({collStats: 'locations'});
        assert.equal(locationStats.ns, db.databaseName + '.locations');
        const activity = locationStats.timeseries;
        assert.equal(activity.bucketsNs, db.databaseName + '.system.buckets.locations');
        assert.equal(activity.bucketCount, 1);
        assert.equal(activity.avgBucketSize, locationStats.size);
        assert.equal(activity.numMeasurementsCommitted, 4);
        assert.equal(activity.numCompressedBucketsConvertedToUnsorted, 1);
        const storage = await locations.aggregate([
            {$collStats: {count: {}, storageStats: {scale: 1024}}},
        ]).next();
        assert.equal(storage.ns, activity.bucketsNs);
        assert.equal(storage.count, activity.bucketCount);
        assert.deepEqual(storage.storageStats.timeseries, activity);
        const proximity = [{$geoNear: {key: 'p', near: point(0), spherical: true,
            distanceField: 'meters', minDistance: 10, maxDistance: 300000}},
        {$project: {_id: 1, meters: {$round: ['$meters', 3]}}}];
        const distances = await locations.aggregate(proximity, {batchSize: 1}).toArray();
        assert.deepEqual(distances.map(row => row._id), [2, 1]);
        assert(Math.abs(distances[0].meters - 111318.845) < 0.001);
        const region = {p: {$geoWithin: {$centerSphere: [[0, 0], 0.02]}}};
        const nearby = await locations.find(region).hint(sphere).sort({_id: 1}).project({_id: 1}).toArray();
        assert.deepEqual(nearby, [{_id: 2}, {_id: 3}]);
        assert.equal(await locations.countDocuments(region), 2);
        assert.equal((await locations.deleteMany(region, {hint: sphere})).deletedCount, 2);
        assert.equal(await locations.countDocuments(), 2);
        const validation = await db.command({validate: 'system.buckets.locations', full: true});
        assert.equal(validation.valid, true);
        assert(validation.keysPerIndex.earth > 0);
        assert.equal(await locations.drop(), true);
        const feed = db.collection('feed');
        await feed.insertMany([1, 2, 3, 4].map(i =>
            ({_id: i, at: instant(i), sensor: 'one', n: i})));
        const destination = {db: db.databaseName, coll: 'archive', timeseries: time};
        const pipeline = [{$sort: {_id: 1}}, {$out: destination}];
        const explained = await feed.aggregate(pipeline).explain('queryPlanner');
        assert.deepEqual(explained.stages.at(-1).$out, destination);
        assert.equal(await catalog('archive'), null);
        assert.deepEqual(await feed.aggregate(pipeline).toArray(), []);
        const archive = db.collection('archive');
        const counts = async () => (await db.command({collStats: 'archive'})).timeseries;
        assert.equal((await counts()).numMeasurementsCommitted, 4);
        const chosen = {at: {$in: [instant(1), instant(3)]}};
        const orPlan = await archive.find(chosen).explain('executionStats');
        assert.equal(orPlan.command.aggregate, 'system.buckets.archive');
        const physicalStats = orPlan.stages[0].$cursor.executionStats;
        assert.equal(physicalStats.totalDocsExamined, 2);
        assert.equal(physicalStats.nReturned, 1);
        assert.equal(physicalStats.executionStages.inputStage.dupsDropped, 1);
        assert.equal(orPlan.stages[1].nReturned, 2);
        const matching = await archive.find(chosen).batchSize(1).toArray();
        assert.deepEqual(matching.map(doc => doc.n), [1, 3]);
        const cutoff = {at: {$gte: instant(2)}};
        const timePlan = await archive.aggregate([{$match: cutoff}]).explain('executionStats');
        assert.equal(timePlan.stages[0].$cursor.queryPlanner.winningPlan.stage, 'CLUSTERED_IXSCAN');
        const unpack = timePlan.stages[1].$_internalUnpackBucket;
        assert.deepEqual(unpack.wholeBucketFilter, {'control.min.at': cutoff.at});
        assert.deepEqual(unpack.eventFilter, cutoff);
        assert.equal(timePlan.stages[1].nReturned, 3);
        await archive.createIndex({n: 1}, {name: 'by_n'});
        const physicalId = async () => (await catalog('system.buckets.archive')).info.uuid.toString();
        const original = await physicalId();
        await assert.rejects(feed.aggregate([{$unset: 'at'}, {$out: 'archive'}]).toArray(),
            error => error.code === 2 && error.message.includes('time-series insert failed'));
        assert.equal(await physicalId(), original);
        assert.equal(await archive.countDocuments(), 4);
        await feed.aggregate([{$match: {n: {$gt: 2}}}, {$out: 'archive'}]).toArray();
        assert.notEqual(await physicalId(), original);
        const saved = await archive.find({n: {$gt: 2}}).hint('by_n').sort({_id: 1}).toArray();
        assert.deepEqual(saved.map(x => x._id), [3, 4]);
        assert.equal((await counts()).numMeasurementsCommitted, 2);
        assert.equal(await archive.drop(), true);
        assert.equal((await stats()).timeseries, before.timeseries);
        results.push([logical, initial, modified, views, ordered, summary, indexes, removed, distances]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node time-series catalogs, indexes, measurements, updates, deletes, geospatial scans, statistics, output and drop passed');
