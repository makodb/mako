import assert from 'node:assert/strict';
import {MongoClient, Binary, Int32, Long, Timestamp, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_measure_node');
    const setup = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false});
    await setup.connect();
    try {
        const rows = db.collection('rows');
        await setup.db(db.databaseName).command({insert: 'rows', bypassEmptyTsReplacement: true, documents: [
            {_id: 0, s: 'cafétéria', binary: new Binary(Buffer.from([1, 2, 3])),
             doc: {x: new Int32(1)}, timestamp: new Timestamp({t: 4294967295, i: 4294967295})},
            {_id: 1, s: '🙂\0', binary: new Binary(Buffer.from([1, 2, 3]), 2),
             doc: {x: Long.fromNumber(1)}, timestamp: new Timestamp({t: 0, i: 0}),
             column: new Binary(Buffer.from([0]), 7)},
        ]});
        const expressions = {stringBytes: {$binarySize: '$s'}, binaryBytes: {$binarySize: '$binary'},
            documentBytes: {$bsonSize: '$doc'}, seconds: {$tsSecond: '$timestamp'},
            increment: {$tsIncrement: '$timestamp'}, columnBytes: {$binarySize: '$column'},
            wrappedBytes: {$bsonSize: {v: '$binary'}}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: expressions}], {batchSize: 1}).toArray();
        assert.deepEqual([projected[0].stringBytes, projected[0].binaryBytes, projected[0].documentBytes], [11, 3, 12]);
        assert.deepEqual([projected[1].stringBytes, projected[1].binaryBytes, projected[1].documentBytes], [5, 7, 16]);
        assert.equal(projected[0].seconds.toString(), '4294967295');
        assert.equal(projected[0].increment.toString(), '4294967295');
        assert.equal(projected[1].seconds.toString(), '0');
        assert.equal(projected[1].increment.toString(), '0');
        assert.deepEqual([projected[0].columnBytes, projected[1].columnBytes], [null, 1]);
        assert.deepEqual(projected.map(row => row.wrappedBytes), [16, 20]);
        const selected = await rows.find({$expr: {$eq: [expressions.seconds, 0]}}, {projection: expressions}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        const grouped = await rows.aggregate([{$group: {_id: null, seconds: {$sum: expressions.seconds}}}]).toArray();
        assert.equal(grouped[0].seconds.toString(), '4294967295');
        assert.equal((await rows.updateMany({}, [{$set: expressions}])).modifiedCount, 2);
        const stored = await rows.find({}, {projection: {s: 0, binary: 0, doc: 0, timestamp: 0, column: 0}}).sort({_id: 1}).toArray();
        assert.deepEqual(stored, projected);
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0, r: '$$r'}}], {
            let: {stamp: new Timestamp({t: 0, i: 17}), r: {$tsIncrement: '$$stamp'}},
        }).toArray();
        assert.equal(bound[0].r.toString(), '17');
        await assert.rejects(rows.aggregate([{$project: {r: {$tsSecond: '$s'}}}]).toArray(), e => e.code === 5687301);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$tsSecond: '$s'}}}}]).toArray(), e => e.code === 7157900);
        await assert.rejects(rows.aggregate([{$group: {_id: null, r: {$first: {$bsonSize: '$s'}}}}]).toArray(), e => e.code === 7158301);
        await assert.rejects(rows.aggregate([{$project: {r: {$literal: new Binary(Buffer.from([0]), 7)}}}]).toArray(), e => e.code === 9);
        await assert.rejects(rows.aggregate([{$project: {r: {$const: new Binary(Buffer.from([0]), 5)}}}]).toArray(), e => e.code === 9);
        observations.push([projected, selected, grouped, stored, bound]);
    } finally {
        await db.dropDatabase();
        await client.close();
        await setup.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node BSON sizes and timestamp components passed');
