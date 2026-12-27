import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';
const addresses = JSON.parse(process.argv[2]);
const results = [];
for (const address of addresses) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await client.connect();
    try {
        const db = client.db('create_index_node');
        const rows = db.collection('rows');
        const result = [];
        result.push(await rows.createIndex({x: 1}));
        result.push(await rows.createIndexes([{key: {u: 1}, name: 'unique', unique: true},
            {key: {'items.x': 1, 'items.y': -1}, name: 'compound'}]));
        await rows.insertMany([{_id: 1, x: 1, u: 1, items: [{x: 1, y: 2}]},
            {_id: 2, x: 1, u: 2, items: [{x: 2, y: 3}]}]);
        for (const operation of [() => rows.insertOne({_id: 3, u: 1}),
            () => rows.updateOne({_id: 2}, {$set: {u: 1}})]) {
            let code = null;
            try { await operation(); } catch (error) { code = error.code; }
            assert.equal(code, 11000);
            result.push(code);
        }
        result.push(await rows.find().sort({_id: 1}).toArray());
        result.push(await rows.listIndexes().toArray());
        const dropped = await db.command({drop: 'rows'});
        assert.equal(dropped.nIndexesWas, 4);
        result.push(dropped);
        results.push(result);
    } finally { await client.db('create_index_node').dropDatabase(); await client.close(); }
}
assert.deepEqual(results[0], results[1]);
console.log('Node index creation, uniqueness, catalog and drop checks passed');
