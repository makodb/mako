import assert from 'node:assert/strict';
import { Decimal128, Long, MongoClient, ServerApiVersion, Timestamp } from 'mongodb';

const addresses = JSON.parse(process.argv[2]);
let scenarios = 0;
for (const address of addresses) {
  for (const stable of [false, true]) {
    const options = {
      directConnection: true,
      retryWrites: false,
      serverSelectionTimeoutMS: 5000,
      maxPoolSize: 4,
      ...(stable ? { serverApi: { version: ServerApiVersion.v1, strict: true, deprecationErrors: true } } : {}),
    };
    const client = new MongoClient(`mongodb://${address}`, options);
    try {
      await client.connect();
      assert.equal((await client.db('admin').command({ ping: 1 })).ok, 1);
      const hello = await client.db('admin').command({ hello: 1 });
      assert.equal(hello.maxWireVersion, 25);
      assert.equal(hello.maxBsonObjectSize, 16 * 1024 * 1024);
      await assert.rejects(client.db('admin').command({ makoNonexistentCommand: 1 }), error => error.code === 59);
      const collection = client.db('node_compatibility').collection(stable ? 'stable' : 'plain');
      await collection.insertMany([{ _id: 'a', value: 1 }, { _id: 'b', value: 2 }, { _id: 'c', value: 3 }]);
      assert.deepEqual(await collection.listIndexes({ batchSize: 1 }).toArray(),
        [{ v: 2, key: { _id: 1 }, name: '_id_' }]);
      assert.deepEqual(await collection.indexes(), [{ v: 2, key: { _id: 1 }, name: '_id_' }]);
      assert.deepEqual(await collection.indexInformation(), { _id_: [['_id', 1]] });
      assert.equal(await collection.indexExists('_id_'), true);
      assert.equal(await collection.indexExists('absent'), false);
      const indexCatalog = await client.db('node_compatibility').command({ listIndexes: collection.collectionName,
        cursor: { batchSize: 0 } }, { promoteLongs: false });
      assert(indexCatalog.cursor.id instanceof Long && !indexCatalog.cursor.id.isZero());
      assert.equal(indexCatalog.cursor.ns, `node_compatibility.${collection.collectionName}`);
      assert.deepEqual(indexCatalog.cursor.firstBatch, []);
      const indexesMore = await client.db('node_compatibility').command({ getMore: indexCatalog.cursor.id,
        collection: collection.collectionName, batchSize: 1 }, { promoteLongs: false });
      assert(indexesMore.cursor.id.isZero());
      assert.deepEqual(indexesMore.cursor.nextBatch, [{ v: 2, key: { _id: 1 }, name: '_id_' }]);
      assert.deepEqual((await collection.find({ _id: /^[ab]$/i }).batchSize(1).toArray())
        .map(row => row._id).sort(), ['a', 'b']);
      assert.deepEqual((await collection.find({ _id: { $in: [/b$/], $not: /^a/ } }).toArray())
        .map(row => row._id), ['b']);
      assert.deepEqual((await collection.find({ value: { $type: 'number', $mod: [2, 1], $bitsAllSet: [0] } })
        .batchSize(1).toArray()).map(row => row._id).sort(), ['a', 'c']);
      assert.deepEqual((await collection.find({ value: { $bitsAllClear: [0], $bitsAnySet: 2, $bitsAnyClear: 3 } })
        .toArray()).map(row => row._id), ['b']);
      assert.deepEqual(await collection.findOne({ _id: 'b' }), { _id: 'b', value: 2 });
      assert.deepEqual(await collection.findOne({ _id: 'b' }, { projection: { _id: 0, renamed: '$value' } }), { renamed: 2 });
      assert.deepEqual((await collection.find({}, { projection: { _id: 1 } }).batchSize(1).toArray()).map(row => row._id).sort(), ['a', 'b', 'c']);
      assert.equal((await collection.find({}).batchSize(1).toArray()).length, 3);
      assert.deepEqual(await collection.aggregate([{ $skip: 1 }, { $limit: 1 }, { $count: 'n' }],
        { batchSize: 1, allowDiskUse: false }).toArray(), [{ n: 1 }]);
      assert.deepEqual((await collection.aggregate([], { batchSize: 1 }).toArray())
        .map(row => row._id).sort(), ['a', 'b', 'c']);
      assert.deepEqual(await collection.aggregate([
        { $set: { pair: ['$value', '$value'] } },
        { $match: { value: { $gte: 2 }, $expr: { $eq: [{ $size: '$pair' }, 2] } } },
        { $project: { _id: 0, value: { $first: '$pair' } } },
      ], { batchSize: 1 }).toArray(), [{ value: 2 }, { value: 3 }]);
      assert.deepEqual(await collection.aggregate([
        { $addFields: { nested: { label: '$_id' } } },
        { $unset: 'value' }, { $replaceRoot: { newRoot: '$nested' } },
        { $match: { label: 'b' } }, { $replaceWith: { found: '$label' } },
      ], { batchSize: 1 }).toArray(), [{ found: 'b' }]);
      assert.deepEqual(await collection.aggregate([
        { $match: { _id: 'b' } }, { $project: { _id: 0, r: { $literal: 1 } } },
      ], { batchSize: 1 }).toArray(), [{ r: 1 }]);
      const expanded = await collection.aggregate([
        { $match: { _id: 'b' } }, { $set: { pair: ['$value', '$value'] } },
        { $unwind: { path: '$pair', includeArrayIndex: 'index' } },
        { $project: { _id: 0, pair: 1, index: 1 } },
      ], { batchSize: 1, promoteLongs: false }).toArray();
      assert(expanded.every(row => row.index instanceof Long));
      assert.deepEqual(expanded.map(row => ({ pair: row.pair, index: row.index.toNumber() })),
        [{ pair: 2, index: 0 }, { pair: 2, index: 1 }]);
      assert.deepEqual(await collection.aggregate([
        { $count: 'n' }, { $set: { values: [1, 2, 3] } },
        { $unwind: '$values' }, { $limit: 1 }, { $count: 'expanded' },
      ], { batchSize: 1 }).toArray(), [{ expanded: 1 }]);
      assert.deepEqual((await collection.find({}, { projection: { _id: 1 } })
        .sort({ value: -1 }).skip(1).limit(2).batchSize(1).allowDiskUse(false).toArray())
        .map(row => row._id), ['b', 'a']);
      assert.deepEqual(await collection.aggregate([
        { $sort: { value: -1 } }, { $skip: 1 }, { $limit: 1 }, { $project: { _id: 1 } },
      ], { batchSize: 1, allowDiskUse: false }).toArray(), [{ _id: 'b' }]);
      assert.deepEqual(await collection.aggregate([
        { $count: 'n' }, { $set: { values: [3, 1, 2] } }, { $unwind: '$values' },
        { $sort: { values: 1 } }, { $limit: 2 }, { $project: { _id: 0, values: 1 } },
      ], { batchSize: 1 }).toArray(), [{ values: 1 }, { values: 2 }]);
      const natural = (await collection.find({}, { projection: { _id: 1 } })
        .hint({ $natural: 1 }).batchSize(1).toArray()).map(row => row._id);
      assert.deepEqual((await collection.find({}, { projection: { _id: 1 } })
        .sort({ $natural: -1 }).hint({ $natural: -1 }).batchSize(1).toArray())
        .map(row => row._id), natural.reverse());
      assert.equal((await collection.deleteOne({ _id: 'a' })).deletedCount, 1);
      assert.deepEqual((await collection.find({ value: { $gte: 2, $lt: 3 } }).batchSize(1).toArray()).map(row => row._id), ['b']);
      assert.equal((await collection.deleteMany({ $or: [{ value: 2 }, { value: 3 }] })).deletedCount, 2);
      assert.deepEqual(await collection.find({}).toArray(), []);
      await collection.insertMany([
        { _id: 'first', items: [{ score: 1 }, { score: 3 }] },
        { _id: 'second', items: [{ score: 4 }, { score: 2 }] },
      ]);
      assert.deepEqual(await collection.find({ 'items.score': { $gte: 3 } },
        { projection: { 'items.$': 1 } }).sort({ _id: 1 }).batchSize(1).toArray(), [
        { _id: 'first', items: [{ score: 3 }] },
        { _id: 'second', items: [{ score: 4 }] },
      ]);
      const changed = await collection.updateOne({ _id: 'first', 'items.score': 3 },
        { $set: { 'items.$.score': 5 } });
      assert.equal(changed.matchedCount, 1);
      assert.equal(changed.modifiedCount, 1);
      const noop = await collection.updateOne({ _id: 'first' }, { $set: { _id: 'first' } });
      assert.equal(noop.matchedCount, 1);
      assert.equal(noop.modifiedCount, 0);
      const upserted = await collection.updateOne({ _id: 'upserted' },
        { $set: { value: 1 }, $setOnInsert: { initial: true } }, { upsert: true });
      assert.equal(upserted.upsertedId, 'upserted');
      assert.equal((await collection.replaceOne({ _id: 'upserted' }, { value: 2 })).modifiedCount, 1);
      assert.deepEqual(await collection.findOne({ _id: 'upserted' }), { _id: 'upserted', value: 2 });
      const bulk = await collection.bulkWrite([
        { updateOne: { filter: { _id: 'upserted' }, update: { $unset: { value: '' } } } },
        { replaceOne: { filter: { _id: 'bulk' }, replacement: { value: 3 }, upsert: true } },
      ]);
      assert.equal(bulk.modifiedCount, 1);
      assert.equal(bulk.upsertedCount, 1);
      await collection.insertOne({ _id: 'arithmetic', balance: Decimal128.fromString('2.00'), count: Long.MAX_VALUE });
      assert.equal((await collection.updateOne({ _id: 'arithmetic' },
        { $inc: { balance: Decimal128.fromString('0.50') }, $max: { high: 4 }, $min: { low: 2 } })).modifiedCount, 1);
      assert.equal((await collection.updateOne({ _id: 'arithmetic' },
        { $mul: { balance: 2 }, $max: { high: 1 }, $min: { low: 5 } })).modifiedCount, 1);
      const arithmetic = await collection.findOne({ _id: 'arithmetic' });
      assert.equal(arithmetic.balance.toString(), '5.00');
      assert.equal(arithmetic.high, 4);
      assert.equal(arithmetic.low, 2);
      await assert.rejects(collection.updateOne({ _id: 'arithmetic' },
        { $inc: { balance: 1, count: 1 } }), error => error.code === 2);
      assert.equal((await collection.findOne({ _id: 'arithmetic' })).balance.toString(), '5.00');
      await collection.insertOne({ _id: 'field_updates', source: 'kept', mask: Long.fromNumber(6) });
      const beforeDate = Date.now();
      assert.equal((await collection.updateOne({ _id: 'field_updates' }, {
        $rename: { source: 'nested.destination' }, $bit: { mask: { xor: Long.fromNumber(3) } },
        $currentDate: { date: false, tick: { $type: 'timestamp' } },
      })).modifiedCount, 1);
      const fields = await collection.findOne({ _id: 'field_updates' }, { promoteLongs: false });
      assert.equal(fields.source, undefined);
      assert.deepEqual(fields.nested, { destination: 'kept' });
      assert(fields.mask instanceof Long);
      assert.equal(fields.mask.toString(), '5');
      assert(fields.date instanceof Date);
      assert(fields.date.getTime() >= beforeDate && fields.date.getTime() <= Date.now());
      assert(fields.tick instanceof Timestamp);
      await collection.updateOne({ _id: 'field_updates' }, { $currentDate: { tick: { $type: 'timestamp' } } });
      assert((await collection.findOne({ _id: 'field_updates' })).tick.greaterThan(fields.tick));
      await collection.insertOne({ _id: 'arrays', values: [Long.fromNumber(1), 3], empty: [] });
      assert.equal((await collection.updateOne({ _id: 'arrays' }, {
        $addToSet: { values: { $each: [1, Long.fromNumber(2), 2] } },
      })).modifiedCount, 1);
      assert.equal((await collection.updateOne({ _id: 'arrays' }, {
        $push: { values: { $each: [4, 0], $position: -1, $sort: 1, $slice: -4 } },
      })).modifiedCount, 1);
      let arrays = await collection.findOne({ _id: 'arrays' }, { promoteLongs: false });
      assert(arrays.values[0] instanceof Long);
      assert(arrays.values[1] instanceof Long);
      assert.deepEqual(arrays.values.map(value => value instanceof Long ? value.toNumber() : value), [1, 2, 3, 4]);
      assert.equal((await collection.updateOne({ _id: 'arrays' }, {
        $push: { values: { $each: [], $sort: 1 } },
      })).modifiedCount, 1);
      assert.equal((await collection.updateOne({ _id: 'arrays' }, {
        $push: { empty: { $each: [], $sort: 1 } },
      })).modifiedCount, 0);
      assert.equal((await collection.updateOne({ _id: 'arrays' }, {
        $addToSet: { values: 1 }, $pop: { empty: 1 },
      })).modifiedCount, 0);
      await collection.updateOne({ _id: 'arrays' }, { $pull: { values: { $gte: 3 } } });
      await collection.updateOne({ _id: 'arrays' }, { $pullAll: { values: [2] } });
      arrays = await collection.findOne({ _id: 'arrays' }, { promoteLongs: false });
      assert.equal(arrays.values.length, 1);
      assert(arrays.values[0] instanceof Long);
      await collection.updateOne({ _id: 'arrays' }, { $pop: { values: -1 } });
      assert.deepEqual((await collection.findOne({ _id: 'arrays' })).values, []);
      await collection.insertOne({ _id: 'filtered', items: [
        { score: Long.fromNumber(1), values: [1, 2] }, { score: Long.fromNumber(2), values: [3] },
      ] });
      assert.equal((await collection.updateOne({ _id: 'filtered' }, {
        $inc: { 'items.$[item].score': 1, 'items.$[item].values.$[value]': 2 },
      }, { arrayFilters: [{ 'item.score': 1 }, { value: { $gt: 1 } }] })).modifiedCount, 1);
      const filtered = await collection.findOne({ _id: 'filtered' }, { promoteLongs: false });
      assert(filtered.items.every(item => item.score instanceof Long));
      assert.deepEqual(filtered.items.map(item => ({ score: item.score.toNumber(), values: item.values })), [
        { score: 2, values: [1, 4] }, { score: 2, values: [3] },
      ]);
      assert.equal((await collection.updateOne({ _id: 'filtered' }, {
        $set: { 'items.$[item].score': 4 },
      }, { arrayFilters: [{ 'item.score': 1 }] })).modifiedCount, 0);
      await assert.rejects(collection.updateOne({ _id: 'filtered' }, {
        $set: { 'items.$[].score': 3, 'items.$[item].score': 4 },
      }, { arrayFilters: [{ 'item.values': 3 }] }), error => error.code === 40);
      assert.deepEqual(await collection.findOne({ _id: 'filtered' }, { promoteLongs: false }), filtered);
      assert.equal((await collection.updateOne({ _id: 'filtered' }, {
        $push: { 'items.$[].values': 5 },
      })).modifiedCount, 1);
      assert.deepEqual((await collection.findOne({ _id: 'filtered' })).items.map(item => item.values), [[1, 4, 5], [3, 5]]);
      await collection.insertOne({ _id: 'pipeline', a: 1, b: 2, values: [1, 2, 3] });
      assert.equal((await collection.updateOne({ _id: 'pipeline' }, [
        { $set: { a: '$b', b: '$a' } },
        { $addFields: { copied: '$a', values: { $slice: ['$values', -2] } } },
        { $unset: 'b' },
      ])).modifiedCount, 1);
      const pipelined = { _id: 'pipeline', a: 2, values: [2, 3], copied: 2 };
      assert.deepEqual(await collection.findOne({ _id: 'pipeline' }), pipelined);
      const conditional = {
        $cond: [{ $and: ['$a', { $not: ['$missing'] }] },
          { $ifNull: ['$missing', '$copied', 0] }, { $slice: [1, 1] }],
      };
      assert.equal((await collection.updateOne({ _id: 'pipeline' }, [
        { $set: { chosen: conditional, fallback: { $switch: {
          branches: [{ case: { $or: [false, '$missing'] }, then: 'unused' }], default: '$a',
        } } } },
      ])).modifiedCount, 1);
      assert.deepEqual(await collection.findOne({ _id: 'pipeline' }, {
        projection: { _id: 0, chosen: 1, fallback: 1, missing: { $ifNull: ['$missing', '$$REMOVE'] } },
      }), { chosen: 2, fallback: 2 });
      await assert.rejects(collection.findOne({ _id: 'pipeline' }, {
        projection: { chosen: conditional },
      }), error => error.code === 28724);
      await collection.updateOne({ _id: 'pipeline' }, [{ $unset: ['chosen', 'fallback'] }]);
      assert.equal((await collection.updateOne({ _id: 'pipeline' }, [{ $replaceWith: '$$ROOT' }])).modifiedCount, 0);
      await assert.rejects(collection.updateOne({ _id: 'pipeline' }, [
        { $set: { a: 9 } }, { $replaceWith: '$a' },
      ]), error => error.code === 40228);
      assert.deepEqual(await collection.findOne({ _id: 'pipeline' }), pipelined);
      const database = client.db(stable ? 'node_catalog_stable' : 'node_catalog_plain');
      assert.deepEqual(await collection.findOne({
        _id: 'pipeline', $expr: { $eq: ['$a', '$copied'] },
      }, { projection: { _id: 0, cmp: { $cmp: ['$a', 3] }, absent: { $eq: ['$missing', null] } } }),
      { cmp: -1, absent: false });
      assert.equal((await collection.updateOne({
        _id: 'pipeline', $expr: { $lt: ['$a', 3] },
      }, [{ $set: { checked: { $gte: ['$a', '$copied'] } } }])).modifiedCount, 1);
      assert.equal((await collection.findOne({ _id: 'pipeline' })).checked, true);
      await assert.rejects(collection.updateOne({ $expr: true }, { $set: { checked: true } },
        { upsert: true }), error => error.code === 224);
      assert.equal((await collection.deleteOne({
        _id: 'pipeline', $expr: { $ne: ['$a', '$copied'] },
      })).deletedCount, 0);
      assert.deepEqual(await collection.findOne({
        _id: 'pipeline', $expr: { $isNumber: '$a' },
      }, { projection: { _id: 0, type: { $type: '$a' }, array: { $isArray: '$values' },
        missing: { $type: '$missing' } } }), { type: 'int', array: true, missing: 'missing' });
      assert.equal((await collection.updateOne({ _id: 'pipeline' }, [
        { $set: { inspected: { $cond: [{ $isArray: '$values' }, { $type: '$values' }, 'invalid'] } } },
      ])).modifiedCount, 1);
      assert.equal((await collection.findOne({ _id: 'pipeline' })).inspected, 'array');
      assert.deepEqual(await collection.findOne({
        _id: 'pipeline', $expr: { $in: [3, '$values'] },
      }, { projection: { _id: 0, first: { $first: '$values' }, last: { $last: '$values' },
        size: { $size: '$values' }, at: { $arrayElemAt: ['$values', 1] } } }),
      { first: 2, last: 3, size: 2, at: 3 });
      assert.equal((await collection.updateOne({ _id: 'pipeline' }, [
        { $set: { selected: { $arrayElemAt: ['$values', -1] } } },
      ])).modifiedCount, 1);
      assert.equal((await collection.findOne({ _id: 'pipeline' })).selected, 3);
      await assert.rejects(collection.updateOne({ _id: 'pipeline' }, [
        { $set: { a: 9 } }, { $set: { selected: { $size: '$a' } } },
      ]), error => error.code === 17124);
      assert.equal((await collection.findOne({ _id: 'pipeline' })).a, 2);
      const indexed = client.db(stable ? 'node_hints_stable' : 'node_hints_plain').collection('rows');
      await indexed.insertMany([{ _id: 'z', rank: 2 }, { _id: 'aa', rank: 3 }, { _id: 'b', rank: 1 }]);
      assert.deepEqual((await indexed.find({}).hint('_id_').batchSize(1).toArray()).map(row => row._id),
        ['aa', 'b', 'z']);
      assert.deepEqual((await indexed.find({}).hint({ _id: 1 }).sort({ _id: -1 }).toArray()).map(row => row._id),
        ['z', 'b', 'aa']);
      assert.deepEqual(await indexed.aggregate([
        { $sort: { rank: 1 } }, { $project: { _id: 0, copy: '$_id' } },
      ], { hint: '_id_', batchSize: 1 }).toArray(), [{ copy: 'b' }, { copy: 'z' }, { copy: 'aa' }]);
      assert.deepEqual((await indexed.aggregate([{ $sort: { _id: 1 } }],
        { hint: { $natural: -1 }, batchSize: 1 }).toArray()).map(row => row._id), ['aa', 'b', 'z']);
      await assert.rejects(indexed.find({}).hint('missing').toArray(), error => error.code === 2);
      await assert.rejects(indexed.aggregate([], { hint: { _id: -1 } }).toArray(), error => error.code === 2);
      const points = client.db(stable ? 'node_points_stable' : 'node_points_plain');
      // insertOne replaces a null _id in this driver; retain the wire value here.
      assert.equal((await points.command({ insert: 'rows', documents: [{ _id: null, a: [1], b: [2] }] })).n, 1);
      // Small random cursor IDs otherwise become JavaScript numbers and are
      // sent back as doubles, which MongoDB correctly rejects for getMore.
      const pointCursor = (await points.command({ find: 'rows', filter: { _id: null }, batchSize: 1 },
        { promoteLongs: false })).cursor;
      assert(pointCursor.id instanceof Long && !pointCursor.id.isZero());
      assert.equal(pointCursor.firstBatch.length, 1);
      const pointEnd = (await points.command({ getMore: pointCursor.id, collection: 'rows', batchSize: 1 },
        { promoteLongs: false })).cursor;
      assert(pointEnd.id instanceof Long && pointEnd.id.isZero());
      assert.deepEqual(pointEnd.nextBatch, []);
      await points.collection('unique').insertOne({ _id: 1, a: 2 });
      for (const query of [
        { $or: [{ _id: 1 }] }, { _id: { $in: [1] } },
        { $or: [{ $and: [{ _id: { $in: [] } }, { $expr: false }] }, { _id: 1 }] },
      ]) {
        const opening = (await points.command({ aggregate: 'unique', pipeline: [{ $match: query }],
          cursor: { batchSize: 0 } }, { promoteLongs: false })).cursor;
        assert(!opening.id.isZero());
        assert.deepEqual(opening.firstBatch, []);
        const ending = (await points.command({ getMore: opening.id, collection: 'unique', batchSize: 1 },
          { promoteLongs: false })).cursor;
        assert(ending.id.isZero());
        assert.deepEqual(ending.nextBatch, [{ _id: 1, a: 2 }]);
      }
      await assert.rejects(points.collection('rows').find({ _id: null }).sort({ a: 1, b: 1 }).toArray(),
        error => error.code === 2);
      await assert.rejects(points.collection('rows').aggregate([
        { $match: { _id: null } }, { $sort: { a: 1, b: 1 } },
      ]).toArray(), error => error.code === 2);
      const joins = client.db(stable ? 'node_lookup_stable' : 'node_lookup_plain');
      await joins.dropDatabase();
      await joins.collection('rows').insertMany([
        { _id: 1, key: [1, 2] }, { _id: 2 }, { _id: 3, key: 3 },
      ]);
      await joins.collection('foreign').insertMany([
        { _id: 10, key: 1 }, { _id: 11, key: 2 }, { _id: 12 },
      ]);
      await joins.collection('foreign').createIndex({ key: 1 });
      const joined = await joins.collection('rows').aggregate([
        { $sort: { _id: 1 } },
        { $lookup: { from: 'foreign', localField: 'key', foreignField: 'key',
          pipeline: [{ $sort: { _id: 1 } }], as: 'matches' } },
      ], { batchSize: 1 }).toArray();
      assert.deepEqual(joined.map(row => row.matches.map(match => match._id)), [[10, 11], [12], []]);
      const correlated = await joins.collection('rows').aggregate([
        { $sort: { _id: 1 } },
        { $lookup: { from: 'foreign', let: { id: '$_id' }, pipeline: [
          { $match: { $expr: { $eq: ['$key', '$$id'] } } },
          { $project: { _id: 1, outer: '$$id' } },
        ], as: 'matches' } },
      ], { batchSize: 1 }).toArray();
      assert.deepEqual(correlated.map(row => row.matches), [[{ _id: 10, outer: 1 }], [{ _id: 11, outer: 2 }], []]);
      const cachedJoin = joins.collection('rows').aggregate([
        { $sort: { _id: 1 } },
        { $lookup: { from: 'foreign', let: { unused: '$_id' },
          pipeline: [{ $sort: { _id: 1 } }], as: 'matches' } },
      ], { batchSize: 1 });
      const firstCachedJoin = await cachedJoin.next();
      assert.deepEqual(firstCachedJoin.matches.map(row => row._id), [10, 11, 12]);
      await joins.collection('foreign').insertOne({ _id: 13, key: 1 });
      const remainingCachedJoins = await cachedJoin.toArray();
      assert.deepEqual(remainingCachedJoins.map(row => row._id), [2, 3]);
      assert.deepEqual(remainingCachedJoins.map(row => row.matches.map(match => match._id)),
        [[10, 11, 12], [10, 11, 12]]);
      await joins.dropDatabase();
      const catalog = await database.createCollection('source');
      await catalog.insertOne({ _id: 'kept' });
      assert.deepEqual((await database.listCollections({}, { nameOnly: true }).toArray()).map(row => row.name), ['source']);
      let renamed = catalog;
      if (stable) {
        await assert.rejects(catalog.rename('destination'), error => error.code === 323);
      } else {
        renamed = await catalog.rename('destination');
      }
      assert.deepEqual(await renamed.findOne({ _id: 'kept' }), { _id: 'kept' });
      assert.equal(await renamed.drop(), true);
      assert.deepEqual(await database.listCollections().toArray(), []);
      await database.collection('before_drop').insertOne({ _id: 1 });
      assert.equal(await database.dropDatabase(), true);
      assert.deepEqual(await database.listCollections().toArray(), []);
      await database.collection('before_drop').insertOne({ _id: 2 });
      assert.deepEqual(await database.collection('before_drop').find({}).toArray(), [{ _id: 2 }]);
      scenarios++;
    } finally {
      await client.close();
    }
  }
}
console.log(JSON.stringify({ driver: 'mongodb@7.7.0', endpoints: addresses.length, scenarios }));
