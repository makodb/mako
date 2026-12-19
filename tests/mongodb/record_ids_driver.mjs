import assert from 'node:assert/strict';
import { Long, MongoClient } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false, promoteLongs: false,
    });
    const db = client.db('driver_record_ids');
    try {
        await db.dropDatabase();
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 20, x: 2}, {_id: -9, x: 3}, {_id: 5, x: 1}]);
        const index = await rows.createIndex({x: 1});
        const projected = await rows.find({}, {
            hint: index, showRecordId: true, batchSize: 1,
            projection: {_id: 1, rid: {$meta: 'recordId'}},
        }).toArray();
        assert.deepEqual(projected.map(row => row._id), [5, 20, -9]);
        assert.deepEqual(projected.map(row => row.rid.toNumber()), [3, 1, 2]);
        for (const row of projected) {
            assert(Long.isLong(row.$recordId));
            assert(row.$recordId.equals(row.rid));
            assert(!('x' in row));
        }
        const keys = await rows.find({}, {hint: index, returnKey: true, batchSize: 1}).toArray();
        assert.deepEqual(keys, [{x: 1}, {x: 2}, {x: 3}]);
        const metadata = await rows.find({}, {
            hint: index, projection: {_id: 1, idx: {$meta: 'indexKey'}, sk: {$meta: 'sortKey'}},
            sort: {_id: -1}, batchSize: 1,
        }).toArray();
        assert.deepEqual(metadata, [
            {_id: 20, idx: {x: 2}, sk: [20]},
            {_id: 5, idx: {x: 1}, sk: [5]},
            {_id: -9, idx: {x: 3}, sk: [-9]},
        ]);
        const pushed = await rows.aggregate([
            {$project: {rid: {$meta: 'recordId'}, idx: {$meta: 'indexKey'}}},
        ], {hint: index, batchSize: 1}).toArray();
        assert.deepEqual(pushed.map(row => row.rid.toNumber()), [3, 1, 2]);
        assert.deepEqual(pushed.map(row => row.idx), keys);
        const residual = await rows.aggregate([
            {$sort: {_id: -1}},
            {$project: {rid: {$meta: 'recordId'}, idx: {$meta: 'indexKey'}, sk: {$meta: 'sortKey'}}},
        ], {hint: index, batchSize: 1}).toArray();
        assert.deepEqual(residual, metadata);
        await rows.updateOne({_id: 20}, {$set: {x: 9}});
        assert.equal((await rows.findOne({_id: 20}, {showRecordId: true})).$recordId.toNumber(), 1);
        await rows.deleteOne({_id: 20});
        await rows.insertOne({_id: 20, x: 4});
        const after = await rows.find({}, {showRecordId: true}).hint({$natural: -1}).toArray();
        assert.deepEqual(after.map(row => [row._id, row.$recordId.toNumber()]), [[20, 4], [5, 3], [-9, 2]]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
