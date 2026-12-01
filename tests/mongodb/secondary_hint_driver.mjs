import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('secondary_hint_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, a: [2, 5]}, {_id: 2, a: 1}, {_id: 3, a: 3}]);
        await rows.createIndex({a: 1}, {name: 'a'});
        const observations = [];
        observations.push(await rows.find({a: {$gte: 2}}).hint('a').sort({a: 1})
            .limit(2).batchSize(1).project({_id: 1}).toArray());
        observations.push(await rows.find().hint({a: 1}).sort({a: -1}).batchSize(2).toArray());
        const cursor = rows.find().hint('a').batchSize(1);
        observations.push(await cursor.next());
        await rows.dropIndex('a');
        await rows.createIndex({a: 1}, {name: 'a'});
        let code = null;
        try { await cursor.next(); } catch (error) { code = error.code; }
        assert.equal(code, 175);
        observations.push(code);
        await cursor.close();
        results.push(observations);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node secondary hints, sorted multikey scans and cursor identity checks passed');
