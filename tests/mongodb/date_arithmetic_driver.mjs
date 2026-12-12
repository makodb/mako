import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion, Long} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_arithmetic_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, date: new Date('2024-01-31T12:00:00Z'), tz: 'UTC'},
            {_id: 1, date: new Date('2024-03-09T17:00:00Z'), tz: 'America/New_York'},
            {_id: 2, date: new Date('2024-11-02T16:00:00Z'), tz: 'America/New_York'},
            {_id: 3, date: new Date(-1), tz: 'UTC'},
            {_id: 4, date: null, tz: 'UTC'},
        ]);
        const expression = {$dateAdd: {startDate: '$date', unit: 'day', amount: 1, timezone: '$tz'}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), [new Date('2024-02-01T12:00:00Z'),
            new Date('2024-03-10T16:00:00Z'), new Date('2024-11-03T17:00:00Z'),
            new Date('1970-01-01T23:59:58.999Z'), null]);
        const selected = await rows.find({$expr: {$eq: [expression, projected[1].r]}}, {projection: {r: expression}}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const grouped = await rows.aggregate([{$sort: {_id: 1}}, {$group: {_id: null, r: {$push: expression}}}]).toArray();
        assert.deepEqual(grouped, [{_id: null, r: projected.map(row => row.r)}]);
        const elapsed = await rows.aggregate([{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateAdd: {startDate: '$date', unit: 'hour', amount: 24, timezone: '$tz'}}}}]).toArray();
        assert.deepEqual(elapsed.map(row => row.r), [new Date('2024-03-10T17:00:00Z'), new Date('2024-11-03T16:00:00Z')]);
        const calendar = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            next: {$dateAdd: {startDate: '$date', unit: 'month', amount: 1}},
            previous: {$dateSubtract: {startDate: '$date', unit: 'month', amount: 1}},
            mapped: {$map: {input: [1, 2, -1], as: 'amount', in: {$dateAdd: {startDate: '$date', unit: 'month', amount: '$$amount'}}}},
            bound: {$let: {vars: {amount: 1}, in: {$dateSubtract: {startDate: '$date', unit: 'year', amount: '$$amount'}}}},
        }}]).toArray();
        assert.deepEqual(calendar, [{next: new Date('2024-02-29T12:00:00Z'), previous: new Date('2023-12-31T12:00:00Z'),
            mapped: [new Date('2024-02-29T12:00:00Z'), new Date('2024-03-31T12:00:00Z'), new Date('2023-12-31T12:00:00Z')],
            bound: new Date('2023-01-31T12:00:00Z')}]);
        const pipeline = [{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}}, {$project: {r: {$dateAdd: {
            startDate: '$date', unit: 'day', amount: '$$amount', timezone: '$tz'}}}}];
        const first = rows.aggregate(pipeline, {let: {amount: 1}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {amount: -1}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [new Date('2024-03-10T16:00:00Z'), new Date('2024-03-08T17:00:00Z'),
            new Date('2024-11-03T17:00:00Z'), new Date('2024-11-01T16:00:00Z')]);
        await first.close(); await second.close();
        const original = await rows.findOne({_id: 0});
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {before: true}}, {$set: {r: {$dateAdd: {
            startDate: '$date', unit: 'day', amount: 1.5}}}}]), error => error.code === 5166405);
        assert.deepEqual(await rows.findOne({_id: 0}), original);
        await assert.rejects(rows.aggregate([{$project: {r: {$dateSubtract: {startDate: '$date', unit: 'day',
            amount: Long.fromString('-9223372036854775808')}}}}]).toArray(), error => error.code === 6045000);
        await assert.rejects(rows.aggregate([{$group: {_id: {$dateSubtract: {startDate: '$date', unit: 'day',
            amount: Long.fromString('-9223372036854775808')}}}}]).toArray(), error => error.code === 7157907);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateAdd: {unit: 'day'}}}}]).toArray(), error => error.code === 5166402);
        observations.push({projected, selected, grouped, elapsed, calendar, cursors});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date arithmetic, DST, month ends, writes and cursor variables passed');
