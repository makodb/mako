import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Int32, Double, Decimal128, Long} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('hashed_index_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: 'string to hash'}, {_id: 1, v: new Int32(1)},
            {_id: 2, v: new Double(1.9)}, {_id: 3, v: Decimal128.fromString('1.9')},
            {_id: 4, v: null}, {_id: 5}, {_id: 6, v: {a: 1, b: 2}},
            {_id: 7, v: {b: 2, a: 1}}, {_id: 8, v: new Int32(2)},
        ]);
        const expression = {$toHashedIndexKey: '$v'};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert(projected.every(row => Long.isLong(row.r)));
        assert.equal(projected[0].r.toString(), '763543691661428748');
        assert(projected[1].r.equals(projected[2].r));
        assert(projected[3].r.equals(projected[8].r));
        assert(projected[4].r.equals(projected[5].r));
        assert(!projected[6].r.equals(projected[7].r));
        const selected = await rows.find({$expr: {$eq: [expression, projected[1].r]}},
            {projection: {r: expression}}).sort({_id: 1}).toArray();
        assert.deepEqual(selected, projected.slice(1, 3));
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 9);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const grouped = await rows.aggregate([{$group: {_id: expression, count: {$sum: 1}}}, {$sort: {_id: 1}}]).toArray();
        assert.equal(grouped.length, 6);
        assert.deepEqual(grouped.map(row => row.count).sort(), [1, 1, 1, 2, 2, 2]);
        const calendar = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            array: {$toHashedIndexKey: [1]}, scalar: {$toHashedIndexKey: 1},
            bound: {$let: {vars: {value: '$v'}, in: {$toHashedIndexKey: '$$value'}}},
            mapped: {$map: {input: [1, 2], as: 'value', in: {$toHashedIndexKey: '$$value'}}},
        }}]).toArray();
        assert(!calendar[0].array.equals(calendar[0].scalar));
        assert(calendar[0].bound.equals(projected[0].r));
        assert.deepEqual(calendar[0].mapped, [projected[1].r, projected[8].r]);
        const pipeline = [{$match: {_id: {$in: [0, 1]}}}, {$sort: {_id: 1}},
            {$project: {r: {$toHashedIndexKey: {value: '$v', salt: '$$salt'}}}}];
        const first = rows.aggregate(pipeline, {let: {salt: 1}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {salt: 2}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row._id), [0, 0, 1, 1]);
        assert(!cursors[0].r.equals(cursors[1].r));
        assert(!cursors[2].r.equals(cursors[3].r));
        await first.close(); await second.close();
        const original = await rows.findOne({_id: 0});
        const bad = {$toHashedIndexKey: {$divide: [1, 0]}};
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {before: true}}, {$set: {r: bad}}]), error => error.code === 2);
        assert.deepEqual(await rows.findOne({_id: 0}), original);
        assert.deepEqual(await db.collection('empty').aggregate([{$project: {r: bad}}]).toArray(), []);
        observations.push({projected, selected, grouped, calendar, cursors});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node hashed BSON values, numeric coercion, ordered fields, writes and cursor variables passed');
