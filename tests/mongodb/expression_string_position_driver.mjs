import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Decimal128} from 'mongodb';
const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('expression_string_position_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([{_id: 0, v: 'aé😀x'}, {_id: 1, v: 'abcabc'}, {_id: 2, v: ''}]);
        const actual = await rows.aggregate([{$sort: {_id: 1}}, {$project: {
            bytes: {$strLenBytes: '$v'}, points: {$strLenCP: '$v'},
            substring: {$substrCP: ['$v', 1, 2]}, alias: {$substr: ['$v', 0, 1]},
            byteIndex: {$indexOfBytes: ['$v', 'x']}, pointIndex: {$indexOfCP: ['$v', 'x']},
        }}], {batchSize: 1}).toArray();
        assert.deepEqual(actual, [
            {_id: 0, bytes: 8, points: 4, substring: 'é😀', alias: 'a', byteIndex: 7, pointIndex: 3},
            {_id: 1, bytes: 6, points: 6, substring: 'bc', alias: 'a', byteIndex: -1, pointIndex: -1},
            {_id: 2, bytes: 0, points: 0, substring: '', alias: '', byteIndex: -1, pointIndex: -1},
        ]);
        const cursors = [1, 2].map(start => rows.find({}, {
            let: {start}, projection: {_id: 1, r: {$substrCP: ['$v', '$$start', 1]}},
            sort: {_id: 1}, batchSize: 1,
        }));
        const interleaved = [];
        for (let index = 0; index < 3; index++) {
            for (let cursor = 0; cursor < 2; cursor++) {
                const row = await cursors[cursor].next();
                assert.deepEqual(row, {_id: index, r: [['é', '😀'], ['b', 'c'], ['', '']][index][cursor]});
                interleaved.push(row);
            }
        }
        await Promise.all(cursors.map(cursor => cursor.close()));
        await rows.updateMany({}, [{$set: {length: {$strLenCP: '$v'}}}]);
        assert.equal((await rows.findOne({_id: 0})).length, 4);
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {changed: true}},
            {$set: {r: {$substrBytes: ['$v', 2, 1]}}}]), error => error.code === 28656);
        assert.equal((await rows.findOne({_id: 0})).changed, undefined);
        const ranges = await rows.aggregate([{$match: {_id: 1}}, {$project: {
            byteRange: {$indexOfBytes: ['$v', 'bc', 0, 2]},
            pointRange: {$indexOfCP: ['$v', 'bc', 0, 2]},
            decimal: {$substrBytes: ['$v', {$literal: Decimal128.fromString('0.9')}, 2]},
            double: {$substrBytes: ['$v', 0.9, 2]},
        }}]).toArray();
        assert.deepEqual(ranges, [{_id: 1, byteRange: -1, pointRange: 1, decimal: 'bc', double: 'ab'}]);
        observations.push([actual, interleaved, ranges]);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node string offsets, Unicode ranges, atomic updates and cursor variables passed');
