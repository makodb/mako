import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('secondary_aggregate_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(Array.from({length: 8}, (_, i) => ({_id: i, p: i % 3, v: 10-i})));
        await rows.createIndex({p: 1, v: -1}, {name: 'candidate'});
        const observations = [];
        observations.push(await rows.aggregate([
            {$match: {p: {$in: [0, 2]}}}, {$sort: {v: 1}}, {$skip: 1}, {$limit: 3}, {$project: {_id: 1}},
        ], {hint: 'candidate', batchSize: 1}).toArray());
        observations.push(await rows.aggregate([{$sort: {v: -1}}, {$count: 'n'}],
            {hint: {p: 1, v: -1}, batchSize: 1}).toArray());
        const live = rows.aggregate([], {hint: 'candidate', batchSize: 1});
        observations.push(await live.next());
        await rows.dropIndex('candidate');
        await rows.createIndex({p: 1, v: -1}, {name: 'candidate'});
        await assert.rejects(live.next(), error => error.code === 175);
        await live.close();
        const buffered = rows.aggregate([{$set: {alias: '$v'}}], {hint: 'candidate', batchSize: 1});
        observations.push(await buffered.next());
        await rows.dropIndex('candidate');
        observations.push(await buffered.toArray());
        const trials = db.collection('trials');
        await trials.insertMany(Array.from({length: 8}, (_, i) => ({_id: i, a: [i % 2, 10+i], payload: 'before'})));
        await trials.createIndex({a: 1}, {name: 'candidate'});
        const trial = trials.aggregate([{$match: {a: {$lt: 2, $gt: 8}}}, {$project: {_id: 1, payload: 1}}],
            {hint: 'candidate', batchSize: 1});
        observations.push(await trial.next());
        await trials.updateMany({}, {$set: {payload: 'after'}});
        const retained = await trial.toArray();
        assert.ok(retained.every(row => row.payload === 'before'));
        observations.push(retained);
        results.push(observations);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node secondary aggregation hints, source lifetimes and trial snapshots passed');
