import assert from 'node:assert/strict';
import { Binary, MongoClient, ServerApiVersion } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        const db = client.db('driver_clustered');
        try {
            await db.dropDatabase();
            const clusteredIndex = {key: {_id: 1}, name: 'physical', unique: true};
            const rows = await db.createCollection('events', {clusteredIndex});
            const info = await db.listCollections({name: 'events'}).next();
            assert.equal(info.options.clusteredIndex.name, 'physical');
            assert.equal(info.idIndex, undefined);
            assert.deepEqual(await rows.listIndexes().toArray(), [
                {v: 2, ...clusteredIndex, clustered: true},
            ]);
            await rows.insertMany([9, 1, 3, 7].map(_id => ({_id, k: 0})));
            const ids = async cursor => (await cursor.toArray()).map(row => row._id);
            const projected = await rows.find({}, {
                batchSize: 1, projection: {_id: 1, rid: {$meta: 'recordId'}},
            }).toArray();
            assert.deepEqual(projected.map(row => row._id), [1, 3, 7, 9]);
            for (const row of projected) {
                assert(row.rid instanceof Binary);
                assert.deepEqual([...row.rid.value()], [43, row._id * 2]);
            }
            const byKey = await rows.createIndex({k: 1});
            assert.deepEqual(await ids(rows.find({}).hint(byKey).batchSize(2)), [1, 3, 7, 9]);
            assert.deepEqual(await ids(rows.find({}).hint('physical').batchSize(1)), [1, 3, 7, 9]);
            assert.deepEqual(await ids(rows.find({}).hint({$natural: -1})), [9, 7, 3, 1]);
            await assert.rejects(rows.insertOne({_id: 3, k: 1}), {code: 11000});
            await assert.rejects(rows.find({}).hint('_id_').toArray(), {code: 2});
            const changed = await rows.findOneAndUpdate({_id: {$lt: 9}}, {$set: {chosen: true}}, {
                sort: {_id: -1}, hint: 'physical', returnDocument: 'after',
            });
            assert.deepEqual(changed, {_id: 7, k: 0, chosen: true});
            assert.deepEqual(await ids(rows.aggregate([
                {$match: {_id: {$gt: 2}}}, {$sort: {_id: -1}},
            ], {batchSize: 1, hint: 'physical'})), [9, 7, 3]);
            assert.equal((await rows.deleteOne({k: 0}, {hint: 'physical'})).deletedCount, 1);
            assert.equal(await rows.findOne({_id: 1}), null);
            const strings = await db.createCollection('names', {
                clusteredIndex, collation: {locale: 'en', strength: 1, numericOrdering: true},
            });
            await strings.insertMany(['a10', 'a1', 'a2'].map(_id => ({_id})));
            await assert.rejects(strings.insertOne({_id: 'Á02'}), {code: 11000});
            assert.deepEqual(await ids(strings.find({}).batchSize(1)), ['a1', 'a2', 'a10']);
            assert.equal((await strings.findOne({_id: 'Á2'}))._id, 'a2');
            assert.equal(await strings.findOne({_id: 'Á2'}, {collation: {locale: 'simple'}}), null);

            if (!strict) {
                const wide = await db.createCollection('wide', {clusteredIndex});
                const id = 'm'.repeat(1024 * 1024 + 10);
                await wide.insertMany([{_id: 'z', tag: 3}, {_id: id, tag: 2}, {_id: 'a', tag: 1}]);
                const projection = {_id: 0, tag: 1};
                assert.deepEqual(await wide.find({}, {projection, batchSize: 1}).toArray(),
                    [{tag: 1}, {tag: 2}, {tag: 3}]);
                assert.deepEqual(await wide.findOne({_id: id}, {projection}), {tag: 2});
                assert.equal((await wide.deleteOne({tag: 2}, {hint: {$natural: 1}})).deletedCount, 1);
            }
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node clustered keys, secondary ties, updates, collation, large identifiers and Stable API passed');
