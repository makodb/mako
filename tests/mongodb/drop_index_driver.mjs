import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const results = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    const db = client.db('drop_index_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 1, a: 1, b: 1}, {_id: 2, a: 2, b: 2}]);
        await rows.createIndexes([{key: {a: 1}, name: 'a', unique: true},
            {key: {b: 1}, name: 'b', hidden: true}]);
        const observations = [];
        for (const operation of [() => rows.dropIndex(['a', 'missing']),
            () => rows.insertOne({_id: 3, a: 1, b: 3})]) {
            let code = null;
            try { await operation(); } catch (error) { code = error.code; }
            observations.push(code);
        }
        assert.deepEqual(observations, [27, 11000]);
        observations.push(await rows.dropIndex('a'));
        await rows.insertOne({_id: 3, a: 1, b: 3});
        observations.push(await rows.listIndexes().toArray());
        observations.push(await rows.dropIndexes());
        observations.push(await rows.listIndexes().toArray());
        observations.push(await rows.find().sort({_id: 1}).toArray());
        results.push(observations);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(results[0], results[1]);
console.log('Node index removal, atomic failure and uniqueness checks passed');
