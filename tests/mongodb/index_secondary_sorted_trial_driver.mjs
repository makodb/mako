import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: false},
    });
    await client.connect();
    const db = client.db('index_secondary_sorted_trial_node');
    const rows = db.collection('rows');
    const result = [];
    try {
        for (const kind of ['find', 'aggregate']) {
            for (const [warmCount, sparse] of [0, 2].flatMap(warm => [false, true].map(value => [warm, value]))) {
                await db.dropDatabase();
                await rows.insertMany(Array.from({length: 150}, (_, offset) => {
                    const i = offset + 1;
                    return {_id: 151 - i, k: [i, i + 200], v: i};
                }));
                await rows.createIndex({k: 1}, {
                    name: 'candidate', sparse,
                });
                const query = {k: {$gte: 1, $lte: 300}};
                const projection = {_id: 1, v: 1};
                const open = batchSize => kind === 'find'
                    ? rows.find(query, {projection, batchSize, sort: {k: 1}})
                    : rows.aggregate([{$match: query}, {$sort: {k: 1}}, {$project: projection}], {batchSize});
                for (let i = 0; i < warmCount; i++) {
                    assert.equal((await open(1000).toArray()).length, 150);
                }
                const cursor = open(1);
                const first = await cursor.next();
                assert.deepEqual(first, {_id: 150, v: 1});
                await rows.updateMany({}, {$set: {v: 999}});
                const rest = await cursor.toArray();
                await cursor.close();
                assert.equal(rest.length, 149);
                assert.equal(new Set([first, ...rest].map(row => row._id)).size, 150);
                result.push({kind, warmCount, sparse, first, rest});
            }
        }
        observations.push(result);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node ordinary and sparse sorted multikey trials, cache reuse and cursor updates passed');
