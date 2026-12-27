import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        await client.connect();
        const db = client.db('read_collation_node');
        try {
            await db.dropDatabase();
            const rows = db.collection('rows');
            await rows.insertMany(['a2', 'é', 'A', 'a10', 'a', 'e\u0301'].map((k, _id) => ({_id, k})));
            await rows.createIndex({k: 1}, {name: 'candidate'});
            const collation = {locale: 'simple', strength: 1, numericOrdering: true, normalization: true};
            const expected = ['A', 'a', 'a10', 'a2', 'e\u0301', 'é'];
            const find = rows.find({}).collation(collation).hint('candidate').sort({k: 1}).batchSize(1);
            assert.deepEqual((await find.toArray()).map(row => row.k), expected);
            const aggregate = rows.aggregate([{$sort: {k: 1}}], {collation, hint: 'candidate', batchSize: 1});
            assert.deepEqual((await aggregate.toArray()).map(row => row.k), expected);
            assert.equal(await rows.countDocuments({k: 'a'}, {collation}), 1);
            assert.equal(await rows.countDocuments({k: 'é'}, {collation}), 1);
            assert.deepEqual(await rows.find({k: 'a'}).collation({}).toArray(), [{_id: 4, k: 'a'}]);
            assert.deepEqual(await db.collection('missing').aggregate([], {collation}).toArray(), []);
            const english = {locale: 'en', strength: 1, numericOrdering: true};
            const insensitive = rows.find({k: 'a'}).collation(english).sort({_id: 1}).batchSize(1);
            assert.equal((await insensitive.next())._id, 2);
            assert.deepEqual(await rows.find({k: 'a'}).toArray(), [{_id: 4, k: 'a'}]);
            assert.equal((await insensitive.next())._id, 4);
            assert.equal(await insensitive.next(), null);
            assert.equal(await rows.countDocuments({k: 'e'}, {collation: english}), 2);
            const distinct = rows.distinct('k', {}, {collation: english});
            if (strict) {
                await assert.rejects(distinct, {code: 323});
            } else {
                assert.deepEqual(await distinct, ['A', 'a2', 'a10', 'é']);
            }
            const numeric = rows.aggregate([{$sort: {k: 1, _id: 1}}], {
                collation: english, hint: 'candidate', batchSize: 1,
            });
            assert.deepEqual((await numeric.toArray()).map(row => row._id), [2, 4, 0, 3, 1, 5]);
            const updated = await rows.updateMany({k: 'a'}, {$set: {match: true}}, {
                collation: english, hint: 'candidate',
            });
            assert.equal(updated.modifiedCount, 2);
            assert.equal(await rows.countDocuments({match: true, k: 'a'}), 1);
            const changed = await rows.findOneAndUpdate({k: 'e'}, {$inc: {n: 1}}, {
                collation: english, sort: {_id: -1}, returnDocument: 'after',
            });
            assert.deepEqual(changed, {_id: 5, k: 'e\u0301', n: 1});
            const removed = await rows.deleteMany({k: 'e'}, {collation: english});
            assert.equal(removed.deletedCount, 2);
            assert.equal(await rows.countDocuments({}), 4);
            const names = db.collection('names');
            await names.createIndex({name: 1}, {name: 'binary'});
            await names.createIndex({name: 1}, {name: 'english', unique: true, collation: english});
            await names.insertMany([{_id: 1, name: 'Á02'}, {_id: 2, name: 'a10'}]);
            await assert.rejects(names.insertOne({_id: 3, name: 'a2'}), {code: 11000});
            const match = await names.findOne({name: 'a2'}, {hint: 'english', collation: english});
            assert.equal(match._id, 1);
            assert.equal(await names.findOne({name: 'a2'}, {hint: 'binary'}), null);
            const ordered = await names.find({}).hint('english').collation(english).sort({name: 1}).toArray();
            assert.deepEqual(ordered.map(row => row._id), [1, 2]);
            const sink = await db.createCollection('sink', {collation: english});
            await sink.createIndex({name: 1}, {unique: true});
            await sink.insertOne({_id: 10, name: 'a2'});
            const publish = [
                {$match: {_id: 1}}, {$unset: '_id'},
                {$merge: {into: 'sink', on: 'name', whenMatched: [{$set: {
                    same: {$eq: ['$name', '$$new.name']},
                }}]}},
            ];
            await assert.rejects(names.aggregate(publish).toArray(), {code: 51183});
            await names.aggregate(publish, {collation: english}).toArray();
            assert.deepEqual(await sink.findOne({name: 'A02'}), {_id: 10, name: 'a2', same: true});
            await names.aggregate([{$out: 'sink'}]).toArray();
            assert.equal((await sink.findOne({name: 'A02'}))._id, 1);
            if (!strict) {
                const result = await db.command({
                    mapReduce: 'sink', query: {name: 'A2'},
                    map: 'function(){emit(this.name,1)}',
                    reduce: 'function(k,values){return Array.sum(values)}', out: {inline: 1},
                });
                assert.deepEqual(result.results, [{_id: 'Á02', value: 1}]);
                const shape = {query: {name: 'X'}, collation: english};
                await db.command({planCacheSetFilter: 'sink', ...shape, indexes: [{name: 1}]});
                const list = () => db.command({planCacheListFilters: 'sink'});
                assert.equal((await list()).filters[0].collation.version, '57.1');
                const forced = () => sink.find({name: 'A2'}).hint('absent').collation(english).toArray();
                assert.equal((await forced())[0]._id, 1);
                await db.command({planCacheClearFilters: 'sink', query: shape.query});
                assert.equal((await list()).filters.length, 1);
                await db.command({planCacheClearFilters: 'sink', ...shape});
                await assert.rejects(forced(), {code: 2});
            }
            const indexes = await names.listIndexes({batchSize: 1}).toArray();
            assert.equal(indexes.find(index => index.name === 'english').collation.version, '57.1');
            assert.equal(indexes.find(index => index.name === 'binary').collation, undefined);
            const places = await db.createCollection('places', {collation: english});
            await places.createIndex({region: 1}, {name: 'inherited'});
            await places.createIndex({region: 1}, {name: 'exact', collation: {locale: 'simple'}});
            await places.insertMany([{_id: 'Café02', region: 'Éast'}, {_id: 'Cafe10', region: 'east'}]);
            await assert.rejects(places.insertOne({_id: 'CAFE2'}), {code: 11000});
            assert.equal((await places.findOne({_id: 'cafe2'}))._id, 'Café02');
            assert.equal(await places.findOne({_id: 'cafe2'}, {collation: {locale: 'simple'}}), null);
            const byRegion = places.find({region: 'East'}).hint('inherited').sort({_id: 1}).batchSize(1);
            assert.deepEqual((await byRegion.toArray()).map(row => row._id), ['Café02', 'Cafe10']);
            const precise = await places.countDocuments({region: 'east'}, {
                hint: 'exact', collation: {locale: 'simple'},
            });
            assert.equal(precise, 1);
            assert.equal((await places.updateMany({region: 'east'}, {$inc: {visits: 1}})).modifiedCount, 2);
            assert.equal((await places.deleteOne({_id: 'CAFE2'})).deletedCount, 1);
            const definitions = await places.listIndexes({batchSize: 1}).toArray();
            assert.deepEqual(definitions.map(i => i.collation?.locale), ['en', 'en', undefined]);
            const bilingual = await db.createCollection('bilingual', {
                viewOn: 'names', pipeline: [{$match: {name: 'a2'}}], collation: english,
            });
            assert.deepEqual(await bilingual.find({}).toArray(), [{_id: 1, name: 'Á02'}]);
            await assert.rejects(bilingual.find({}).collation({locale: 'simple'}).toArray(), {code: 167});
            const child = await db.createCollection('child', {viewOn: 'bilingual', collation: english});
            assert.equal(await child.countDocuments({name: 'A002'}), 1);
            await assert.rejects(db.createCollection('conflict', {viewOn: 'bilingual'}), {code: 167});
            const joined = await names.aggregate([{$lookup: {
                from: 'child', localField: 'name', foreignField: 'name', as: 'hits',
            }}, {$sort: {_id: 1}}], {collation: english, batchSize: 1}).toArray();
            assert.deepEqual(joined.map(row => row.hits.length), [1, 0]);
            const legacy = await db.createCollection('legacy', {idIndex: {
                key: {_id: 1}, name: 'custom', v: 1,
            }});
            assert.deepEqual(await legacy.listIndexes().toArray(), [{v: 1, key: {_id: 1}, name: '_id_'}]);
            await assert.rejects(rows.find({}).collation({locale: 1}).toArray(), {code: 14});
            await assert.rejects(rows.aggregate([], {collation: {locale: 'simple', strength: 6}}).toArray(), {code: 2});
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node collation reads, writes, indexes, outputs, filters, cursor continuation and Stable API passed');
