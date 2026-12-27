import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('count_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, a: [1, 2]}, {_id: 2, a: 3}, {_id: 3}]);
        await rows.createIndex({a: 1}, {name: 'candidate'});
        const observations = [await rows.estimatedDocumentCount(),
            await rows.estimatedDocumentCount({maxTimeMS: 0, comment: {driver: 'count'}}),
            await db.collection('missing').estimatedDocumentCount()];
        for (const command of [
            {count: 'rows', hint: 'candidate'},
            {count: 'rows', query: {a: {$gte: 1}}, hint: 'candidate', skip: 1, limit: -1},
            {count: 'rows', readConcern: {level: 'majority'}},
        ]) {
            observations.push((await db.command(command)).n);
        }
        assert.deepEqual(observations, [3, 3, 0, 3, 1, 3]);
        results.push(observations);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node count and estimatedDocumentCount passed');
