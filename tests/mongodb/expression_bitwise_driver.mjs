import assert from 'node:assert/strict';
import {MongoClient, Int32, Long, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_bitwise_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, a: new Int32(5), b: Long.fromNumber(3)},
            {_id: 1, a: new Int32(-2147483648), b: Long.fromString('4294967295')},
            {_id: 2, a: Long.MAX_VALUE, b: Long.MIN_VALUE},
        ]);
        const expressions = {and: {$bitAnd: ['$a', '$b']}, or: {$bitOr: ['$a', '$b']},
                             xor: {$bitXor: ['$a', '$b']}, not: {$bitNot: '$a'}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: expressions}], {batchSize: 1}).toArray();
        assert.equal(projected[0].and.toString(), '1');
        assert.equal(projected[0].or.toString(), '7');
        assert.equal(projected[0].xor.toString(), '6');
        assert.equal(projected[0].not, -6);
        assert.equal(projected[1].and.toString(), '2147483648');
        assert.equal(projected[1].or.toString(), '-1');
        assert.equal(projected[1].xor.toString(), '-2147483649');
        assert.equal(projected[2].not.toString(), Long.MIN_VALUE.toString());
        const selected = await rows.find({$expr: {$eq: [expressions.and, 1]}}, {projection: expressions}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const grouped = await rows.aggregate([{$group: {_id: null, n: {$sum: expressions.and}}}]).toArray();
        assert.equal(grouped[0].n.toString(), '2147483649');
        assert.equal((await rows.updateMany({}, [{$set: expressions}])).modifiedCount, 3);
        const stored = await rows.find({}, {projection: {a: 0, b: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r',
            and: {$bitAnd: []}, or: {$bitOr: []}, xor: {$bitXor: []}}}], {
            let: {mask: Long.fromNumber(3), r: {$bitNot: '$$mask'}},
        }).toArray();
        assert.equal(bound[0].r.toString(), '-4');
        assert.deepEqual([bound[0].and, bound[0].or, bound[0].xor], [-1, 0, 0]);
        await assert.rejects(rows.aggregate([{$project: {r: {$bitAnd: ['$a', 1.5]}}}]).toArray(), error => error.code === 14);
        await assert.rejects(rows.aggregate([{$project: {r: {$bitNot: 'x'}}}]).toArray(), error => error.code === 28765);
        await assert.rejects(rows.aggregate([{$group: {_id: {$bitOr: '$a'}, r: {$first: {$divide: ['$a', 0]}}}}]).toArray(), error => error.code === 2);
        observations.push([projected, selected, grouped, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node integer bitwise expressions passed');
