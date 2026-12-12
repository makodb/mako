import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

function samples(values) {
    assert.ok(values.length > 0);
    for (const value of values) {
        assert.equal(typeof value, 'number');
        assert.ok(Number.isFinite(value) && value >= 0 && value < 1);
    }
    if (values.length >= 16) assert.ok(new Set(values).size > 1);
}

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('random_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 32}, (_, _id) => ({_id})));
        const random = {$rand: {}};
        const projected = await rows.aggregate([{$project: {r: random}}], {batchSize: 1}).toArray();
        assert.equal(projected.length, 32);
        samples(projected.map(row => row.r));
        const selected = await rows.find({$expr: {$lt: [random, 1]}}, {projection: {r: random}, batchSize: 1}).toArray();
        assert.equal(selected.length, 32);
        samples(selected.map(row => row.r));
        const grouped = await rows.aggregate([{$group: {_id: null, r: {$push: random}}}]).toArray();
        assert.equal(grouped[0].r.length, 32);
        samples(grouped[0].r);
        const variable = {$let: {vars: {sample: random}, in: ['$$sample', '$$sample']}};
        const paired = await rows.aggregate([{$project: {r: variable}}]).toArray();
        paired.forEach(row => assert.equal(row.r[0], row.r[1]));
        samples(paired.map(row => row.r[0]));
        assert.equal((await rows.updateMany({}, [{$set: {r: random}}])).modifiedCount, 32);
        samples((await rows.find().toArray()).map(row => row.r));
        const changed = await rows.findOneAndUpdate({_id: 0}, [{$set: {pair: variable}}], {returnDocument: 'after'});
        assert.equal(changed.pair[0], changed.pair[1]);
        samples([changed.pair[0]]);
        const first = rows.aggregate([{$project: {r: '$$sample'}}], {let: {sample: random}, batchSize: 1});
        const second = rows.aggregate([{$project: {r: '$$sample'}}], {let: {sample: random}, batchSize: 1});
        const a = await first.next(), b = await second.next();
        samples([a.r, b.r]);
        assert.equal((await first.next()).r, a.r);
        assert.equal((await second.next()).r, b.r);
        await first.close();
        await second.close();
        await db.collection('foreign').insertOne({_id: 0});
        const joined = await rows.aggregate([{$lookup: {from: 'foreign', pipeline: [{$project: {r: random}}], as: 'joined'}}], {batchSize: 1}).toArray();
        samples(joined.map(row => row.joined[0].r));
        await db.createCollection('random_view', {viewOn: 'rows', pipeline: [{$project: {r: random}}]});
        samples((await db.collection('random_view').find().toArray()).map(row => row.r));
        await assert.rejects(rows.aggregate([{$project: {r: {$rand: {value: 1}}}}]).toArray(), error => error.code === 3040501);
        await assert.rejects(rows.aggregate([{$project: {r: {$rand: 1}}}]).toArray(), error => error.code === 10065);
        const original = await rows.findOne({_id: 0});
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {before: true}}, {$set: {r: {$rand: {value: 1}}}}]), error => error.code === 3040501);
        assert.deepEqual(await rows.findOne({_id: 0}), original);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
console.log('Node random samples, scopes, lookup replay, views, updates and cursor variables passed');
