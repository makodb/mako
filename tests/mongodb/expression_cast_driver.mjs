import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_cast_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany(['42', '3.14', 'bad', null].map((v, _id) => ({_id, v, r: 'old'})));
        const convert = {$convert: {input: '$v', to: 'int', onError: 'ERROR', onNull: '$$REMOVE'}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: convert}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected, [{_id: 0, r: 42}, {_id: 1, r: 'ERROR'}, {_id: 2, r: 'ERROR'}, {_id: 3}]);
        const selected = await rows.find({$expr: {$gt: [{$convert: {input: '$v', to: 'int', onError: -1}}, 0]}},
            {projection: {r: convert}}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        const updated = await rows.updateMany({}, [{$set: {r: convert}}]);
        assert.equal(updated.modifiedCount, 4);
        assert.deepEqual(await rows.find({}, {projection: {v: 0}}).sort({_id: 1}).toArray(), projected);
        const first = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$toInt: '$$x'}}}], {let: {x: '16'}, batchSize: 1});
        const second = rows.aggregate([{$sort: {_id: 1}}, {$project: {r: {$toInt: '$$x'}}}], {let: {x: '32'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [16, 32, 16, 32]);
        await first.close(); await second.close();
        const types = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            decimal: {$toDecimal: '1.2345678901234567890123456789012345'},
            date: {$toDate: '2020-01-02T03:04:05+02:30'},
            oid: {$toObjectId: '00112233445566778899aabb'},
            uuid: {$toUUID: '00112233-4455-6677-8899-aabbccddeeff'},
            binary: {$convert: {input: 'YQ=', to: 'binData', format: 'base64url'}},
            truth: {$toBool: ''}}}]).toArray();
        assert.equal(types[0].decimal.toString(), '1.234567890123456789012345678901234');
        assert.equal(types[0].date.toISOString(), '2020-01-02T00:34:05.000Z');
        assert.equal(types[0].oid.toHexString(), '00112233445566778899aabb');
        assert.equal(types[0].uuid.sub_type, 4);
        assert.equal(Buffer.from(types[0].uuid.buffer).toString('hex'), '00112233445566778899aabbccddeeff');
        assert.equal(Buffer.from(types[0].binary.buffer).toString('hex'), '61');
        assert.equal(types[0].truth, true);
        await assert.rejects(rows.updateOne({_id: 2}, [{$set: {before: true}}, {$set: {r: {$toInt: '$v'}}}]),
            error => error.code === 241);
        assert.deepEqual(await rows.findOne({_id: 2}), {_id: 2, v: 'bad', r: 'ERROR'});
        await assert.rejects(rows.aggregate([{$project: {r: {$convert: {input: '$v', to: 'int', format: 'bad', onError: 0}}}}]).toArray(),
            error => error.code === 4341125);
        observations.push([projected, selected, cursors, types]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node conversions, fallbacks, BSON types, writes and cursor variables passed');
