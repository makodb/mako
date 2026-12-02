import assert from 'node:assert/strict';
import {MongoClient, Decimal128, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_round_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 4.56}, {_id: 1, v: Decimal128.fromString('4.56')}]);
        const expressions = {remainder: {$mod: ['$v', 2]}, rounded: {$round: ['$v', 2]}, truncated: {$trunc: ['$v', 2]}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: expressions}], {batchSize: 1}).toArray();
        assert.equal(projected[0].rounded, 4.56);
        assert.equal(projected[0].truncated, 4.55);
        assert.equal(projected[1].remainder.toString(), '0.56');
        assert.equal(projected[1].rounded.toString(), '4.56');
        assert.equal(projected[1].truncated.toString(), '4.56');
        const selected = await rows.find({$expr: {$eq: [expressions.truncated, 4.55]}}, {projection: expressions}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const grouped = await rows.aggregate([{$group: {_id: null, n: {$sum: {$round: '$v'}}}}]).toArray();
        assert.equal(grouped[0].n.toString(), '10');
        const updated = await rows.updateMany({}, [{$set: expressions}]);
        assert.equal(updated.modifiedCount, 2);
        const stored = await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r', ties: {$round: 2.5}, negative: {$mod: [-13, 9]}}}], {
            let: {x: Decimal128.fromString('1.25'), r: {$round: ['$$x', 1]}},
        }).toArray();
        assert.equal(bound[0].r.toString(), '1.2');
        assert.equal(bound[0].ties, 2);
        assert.equal(bound[0].negative, -4);
        await assert.rejects(rows.aggregate([{$project: {r: {$mod: ['$v', 0]}}}]).toArray(), error => error.code === 16610);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$mod: ['$v', 0]}}}}]).toArray(), error => error.code === 4848403);
        await assert.rejects(rows.aggregate([{$project: {r: {$round: [Long.MAX_VALUE, -1]}}}]).toArray(), error => error.code === 51080);
        observations.push([projected, selected,grouped, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node remainder, round and truncation expressions passed');
