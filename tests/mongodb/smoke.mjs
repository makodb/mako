import assert from 'node:assert/strict';
import { Decimal128, Long, MongoClient, ServerApiVersion } from 'mongodb';

for (const stable of [false, true]) {
  const client = new MongoClient(`mongodb://${process.argv[2]}`, {
    directConnection: true,
    retryWrites: false,
    serverSelectionTimeoutMS: 5000,
    ...(stable ? { serverApi: { version: ServerApiVersion.v1, strict: true } } : {}),
  });
  try {
    await client.connect();
    const collection = client.db('storage_smoke').collection(stable ? 'node_stable' : 'node_plain');
    await collection.createIndex({ k: 1 }, { unique: true });
    await collection.insertMany([
      { _id: 1, k: 'a', n: 2, wide: Long.fromString('9007199254740993'), decimal: Decimal128.fromString('1.25') },
      { _id: 2, k: 'b', n: 3 },
    ]);
    const row = await collection.findOne({ _id: 1 }, { promoteLongs: false });
    assert.equal(row.wide.toString(), '9007199254740993');
    assert.equal(row.decimal.toString(), '1.25');
    assert.deepEqual((await collection.find().sort({ _id: 1 }).batchSize(1).toArray()).map(row => row._id), [1, 2]);
    await assert.rejects(collection.insertOne({ _id: 3, k: 'a' }), error => error.code === 11000);
    assert.equal((await collection.updateOne({ _id: 1 }, { $inc: { n: 1 } })).modifiedCount, 1);
    assert.deepEqual(await collection.aggregate([{ $group: { _id: null, total: { $sum: '$n' } } }]).toArray(), [{ _id: null, total: 6 }]);
    const combined = await collection.aggregate([
      { $unionWith: { coll: collection.collectionName, pipeline: [{ $match: { k: 'b' } }] } },
      { $project: { _id: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(combined.map(row => row._id).sort(), [1, 2, 2]);
    const ranked = await collection.aggregate([
      { $setWindowFields: { sortBy: { _id: -1 }, output: {
        rank: { $rank: {} }, dense: { $denseRank: {} }, pos: { $documentNumber: {} },
        seen: { $locf: '$k' }, amount: { $linearFill: '$n' },
        total: { $sum: '$n' }, running: { $sum: '$n', window: { documents: ['unbounded', 'current'] } },
        next: { $first: '$k', window: { documents: [1, 1] } },
        previous: { $shift: { output: '$k', by: -1, default: 'first' } },
        lead: { $shift: { output: '$k', by: 1, default: 'last' } },
        average: { $expMovingAvg: { input: '$_id', N: 3 } },
        weighted: { $expMovingAvg: { input: '$_id', alpha: 0.25 } },
        first: { $firstN: { input: '$k', n: 1 } },
        last: { $lastN: { input: '$k', n: 1 }, window: { documents: ['unbounded', 'current'] } },
        low: { $minN: { input: '$_id', n: 2 }, window: { documents: [-1, 0] } },
        high: { $maxN: { input: '$_id', n: 2 } },
      } } },
      { $project: { _id: 1, rank: 1, dense: 1, pos: 1, seen: 1, amount: 1, total: 1, running: 1,
                    next: 1, previous: 1, lead: 1, average: 1, weighted: 1, first: 1, last: 1, low: 1, high: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(ranked, [
      { _id: 2, rank: 1, dense: 1, pos: 1, seen: 'b', amount: 3, total: 6, running: 3,
        next: 'a', previous: 'first', lead: 'a', average: 2, weighted: 2,
        first: ['b'], last: ['b'], low: [2], high: [2, 1] },
      { _id: 1, rank: 2, dense: 2, pos: 2, seen: 'a', amount: 3, total: 6, running: 6,
        next: null, previous: 'b', lead: 'last', average: 1.5, weighted: 1.75,
        first: ['b'], last: ['a'], low: [1, 2], high: [2, 1] },
    ]);
    const selections = await collection.aggregate([
      { $setWindowFields: { sortBy: { _id: 1 }, output: {
        first: { $top: { sortBy: { k: -1 }, output: '$_id' } },
        last: { $bottom: { sortBy: { n: 1 }, output: '$k' }, window: { documents: [-1, 0] } },
        best: { $topN: { sortBy: { k: -1 }, output: '$k', n: 2 }, window: { range: [0, 1] } },
        tail: { $bottomN: { sortBy: { n: 1, k: 1 }, output: '$_id', n: 1 } },
      } } },
      { $project: { first: 1, last: 1, best: 1, tail: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(selections, [
      { _id: 1, first: 2, last: 'a', best: ['b', 'a'], tail: [2] },
      { _id: 2, first: 2, last: 'b', best: ['b'], tail: [2] },
    ]);
    await assert.rejects(collection.aggregate([
      { $project: { t: { $toDate: '$_id' } } },
    ]).toArray(), error => error.code === 241 && error.codeName === 'ConversionFailure'
      && error.message.endsWith('Unsupported conversion from int to date in $convert with no onError value'));
    const tagged = await collection.aggregate([
      { $limit: 1 },
      { $project: { data: { $convert: { input: '6162', to: { type: 'binData', subtype: 255 }, format: 'hex' } } } },
    ]).next();
    assert.equal(tagged.data.sub_type, 255);
    assert.equal(Buffer.from(tagged.data.value()).toString('hex'), '6162');
    await assert.rejects(collection.aggregate([
      { $project: { n: { $toInt: '$k' } } },
    ]).toArray(), error => error.code === 241 && error.message.includes("Failed to parse number '")
      && error.message.endsWith('Did not consume whole string.'));
    const converted = await collection.aggregate([
      { $project: { t: { $convert: { input: '$_id', to: 'date', onError: 'not a date' } } } },
      { $sort: { _id: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(converted, [{ _id: 1, t: 'not a date' }, { _id: 2, t: 'not a date' }]);
    const grid = await collection.aggregate([
      { $project: { t: { $toDate: { $multiply: ['$_id', Long.fromNumber(120000)] } }, sensor: 'A' } },
      { $densify: { field: 't', partitionByFields: ['sensor'],
        range: { bounds: 'partition', step: 1, unit: 'minute' } } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(grid, [
      { _id: 1, t: new Date(120000), sensor: 'A' },
      { sensor: 'A', t: new Date(180000) },
      { _id: 2, t: new Date(240000), sensor: 'A' },
    ]);
    const measurements = await collection.aggregate([
      { $set: { t: { $toDate: { $multiply: ['$_id', Long.fromNumber(60000)] } } } },
      { $setWindowFields: { sortBy: { t: 1 }, output: {
        slope: { $derivative: { input: '$_id', unit: 'minute' }, window: { documents: [-1, 0] } },
        area: { $integral: { input: '$_id', unit: 'minute' }, window: { range: [-1, 0], unit: 'minute' } },
      } } },
      { $project: { slope: 1, area: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(measurements, [
      { _id: 1, slope: null, area: 0 },
      { _id: 2, slope: 1, area: 1.5 },
    ]);
    const covariance = await collection.aggregate([
      { $setWindowFields: { sortBy: { _id: 1 }, output: {
        population: { $covariancePop: ['$_id', '$_id'] },
        sample: { $covarianceSamp: ['$_id', '$_id'], window: { documents: [-1, 0] } },
        total: { $sum: '$_id', window: { range: [0, 1] } },
        mean: { $avg: '$_id', window: { documents: [-1, 0] } },
      } } },
      { $project: { population: 1, sample: 1, total: 1, mean: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(covariance, [
      { _id: 1, population: 0.25, sample: null, total: 3, mean: 1 },
      { _id: 2, population: 0.25, sample: 0.5, total: 2, mean: 1.5 },
    ]);
    const windowStats = await collection.aggregate([
      { $setWindowFields: { sortBy: { _id: 1 }, output: {
        median: { $median: { input: '$_id', method: 'approximate' } },
        values: { $addToSet: '$k', window: { documents: [-1, 0] } },
        percentiles: { $percentile: { input: '$_id', p: [1, 0, 0.5], method: 'approximate' },
          window: { documents: ['unbounded', 'current'] } },
      } } },
      { $project: { _id: 1, median: 1, values: { $sortArray: { input: '$values', sortBy: 1 } }, percentiles: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(windowStats, [
      { _id: 1, median: 1, values: ['a'], percentiles: [1, 1, 1] },
      { _id: 2, median: 1, values: ['a', 'b'], percentiles: [2, 1, 1] },
    ]);
    const ranges = await collection.aggregate([
      { $set: { day: { $cond: [{ $eq: ['$_id', 1] }, new Date('2024-01-31'), new Date('2024-02-29')] } } },
      { $setWindowFields: { sortBy: { _id: 1 }, output: {
        total: { $sum: '$n', window: { range: [-1, 0] } },
      } } },
      { $setWindowFields: { sortBy: { day: 1 }, output: {
        nextMonth: { $push: '$_id', window: { range: [0, 1], unit: 'month' } },
      } } },
      { $project: { _id: 1, total: 1, nextMonth: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(ranges, [
      { _id: 1, total: 3, nextMonth: [1, 2] },
      { _id: 2, total: 6, nextMonth: [2] },
    ]);
    const fill = collection.aggregate([
      { $fill: { sortBy: { _id: 1 }, output: { wide: { method: 'locf' }, filled: { value: '$k' } } } },
      { $project: { _id: 0, wide: 1, filled: 1 } },
    ], { batchSize: 1, promoteLongs: false });
    if (stable) {
      await assert.rejects(fill.toArray(), error => error.code === 323);
    } else {
      const values = await fill.toArray();
      assert.deepEqual(values.map(row => [row.filled, row.wide.toString()]), [
        ['a', '9007199254740993'], ['b', '9007199254740993'],
      ]);
    }
    const buckets = await collection.aggregate([
      { $bucketAuto: { groupBy: '$k', buckets: 2, output: { total: { $sum: '$n' } } } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(buckets, [
      { _id: { min: 'a', max: 'b' }, total: 3 },
      { _id: { min: 'b', max: 'b' }, total: 3 },
    ]);
    const redacted = await collection.aggregate([
      { $set: { parts: [{ visible: true }, { visible: false }] } },
      { $redact: { $cond: [{ $eq: ['$visible', false] }, '$$PRUNE', '$$DESCEND'] } },
      { $project: { _id: 0, parts: 1 } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(redacted, [{ parts: [{ visible: true }] }, { parts: [{ visible: true }] }]);
    const sample = await collection.aggregate([
      { $sample: { size: 1 } },
      { $project: { key: { $meta: 'randVal' } } },
    ], { batchSize: 1 }).toArray();
    assert.equal(sample.length, 1);
    assert.ok([1, 2].includes(sample[0]._id));
    assert.ok(sample[0].key >= 0 && sample[0].key < 1);
    const stats = await collection.aggregate([
      { $collStats: { count: {}, storageStats: {} } },
      { $project: { count: 1, indexes: '$storageStats.nindexes' } },
    ]).toArray();
    assert.deepEqual(stats, [{ count: 2, indexes: 2 }]);
    const edges = client.db('storage_smoke').collection(stable ? 'edges_stable' : 'edges_plain');
    await edges.insertMany([{ _id: 1, next: [2, 3] }, { _id: 2, next: 3 }, { _id: 3, next: 1 }]);
    const paths = await collection.aggregate([
      { $graphLookup: { from: edges.collectionName, startWith: '$_id', connectToField: '_id',
                        connectFromField: 'next', depthField: 'depth', as: 'links' } },
      { $unwind: '$links' },
      { $sort: { _id: 1, 'links._id': 1 } },
      { $project: { _id: 1, target: '$links._id', depth: '$links.depth' } },
    ], { batchSize: 1 }).toArray();
    assert.deepEqual(paths.map(p => [p._id, p.target, p.depth]), [
      [1, 1, 0], [1, 2, 1], [1, 3, 1], [2, 1, 2], [2, 2, 0], [2, 3, 1],
    ]);
    const output = client.db('storage_smoke').collection(stable ? 'out_stable' : 'out_plain');
    await output.createIndex({ k: 1 }, { unique: true });
    await output.insertOne({ _id: 10, k: 'old' });
    await collection.aggregate([{ $project: { k: 1 } }, { $out: output.collectionName }]).toArray();
    const published = [{ _id: 1, k: 'a' }, { _id: 2, k: 'b' }];
    assert.deepEqual(await output.find().sort({ _id: 1 }).toArray(), published);
    await assert.rejects(collection.aggregate([
      { $set: { k: 'duplicate' } }, { $out: output.collectionName },
    ]).toArray(), error => error.code === 11000);
    assert.deepEqual(await output.find().sort({ _id: 1 }).toArray(), published);
    const sink = client.db('storage_smoke').collection(stable ? 'merge_stable' : 'merge_plain');
    await sink.insertMany([{ _id: 1, old: true }, { _id: 10, k: 'untouched' }]);
    await collection.aggregate([{ $project: { k: 1 } }, { $merge: sink.collectionName }]).toArray();
    assert.deepEqual(await sink.find().sort({ _id: 1 }).toArray(), [
      { _id: 1, old: true, k: 'a' }, { _id: 2, k: 'b' }, { _id: 10, k: 'untouched' },
    ]);
  } finally {
    await client.close();
  }
}
console.log(JSON.stringify({ node_scenarios: 2 }));
