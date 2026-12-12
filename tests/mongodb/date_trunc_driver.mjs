import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_trunc_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, date: new Date('2024-01-31T12:00:00Z'), tz: 'UTC'},
            {_id: 1, date: new Date('2024-03-10T07:30:00Z'), tz: 'America/New_York'},
            {_id: 2, date: new Date('2024-11-03T06:30:00Z'), tz: 'America/New_York'},
            {_id: 3, date: new Date(-1), tz: 'UTC'},
            {_id: 4, date: null, tz: 'UTC'},
        ]);
        const base = {date: '$date', unit: 'day', timezone: '$tz'};
        const expression = {$dateTrunc: base};
        const expected = ['2024-01-31T00:00:00Z', '2024-03-10T05:00:00Z',
            '2024-11-03T04:00:00Z', '1969-12-31T00:00:00Z'].map(value => new Date(value));
        expected.push(null);
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), expected);
        const selected = await rows.find({$expr: {$eq: [expression, expected[0]]}}, {projection: {r: expression}}).toArray();
        assert.deepEqual(selected, [projected[0]]);
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const grouped = await rows.aggregate([{$sort: {_id: 1}}, {$group: {_id: null, r: {$push: expression}}}]).toArray();
        assert.deepEqual(grouped, [{_id: null, r: expected}]);
        const hours = await rows.aggregate([{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateTrunc: {...base, unit: 'hour', binSize: 2}}}}]).toArray();
        assert.deepEqual(hours.map(row => row.r), [new Date('2024-03-10T07:00:00Z'), new Date('2024-11-03T05:00:00Z')]);
        const calendar = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            mapped: {$map: {input: ['month', 'day', 'hour'], as: 'unit', in: {$dateTrunc: {...base, unit: '$$unit'}}}},
            bound: {$let: {vars: {bin: 3}, in: {$dateTrunc: {...base, unit: 'month', binSize: '$$bin'}}}},
        }}]).toArray();
        assert.deepEqual(calendar, [{mapped: [new Date('2024-01-01T00:00:00Z'), expected[0], new Date('2024-01-31T12:00:00Z')], bound: new Date('2024-01-01T00:00:00Z')}]);
        const weeks = await rows.aggregate([{$match: {_id: 1}}, {$project: {_id: 0,
            sunday: {$dateTrunc: {...base, unit: 'week', startOfWeek: 'SUN'}},
            monday: {$dateTrunc: {...base, unit: 'week', startOfWeek: 'Monday'}},
        }}]).toArray();
        assert.deepEqual(weeks, [{sunday: expected[1], monday: new Date('2024-03-04T05:00:00Z')}]);
        const pipeline = [{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateTrunc: {...base, unit: '$$unit'}}}}];
        const first = rows.aggregate(pipeline, {let: {unit: 'day'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {unit: 'hour'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [expected[1], new Date('2024-03-10T07:00:00Z'), expected[2], new Date('2024-11-03T06:00:00Z')]);
        await first.close(); await second.close();
        const original = await rows.findOne({_id: 0});
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {before: true}},
            {$set: {r: {$dateTrunc: {...base, date: true}}}}]), error => error.code === 5439012);
        assert.deepEqual(await rows.findOne({_id: 0}), original);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateTrunc: {
            date: new Date(0)}}}}]).toArray(), error => error.code === 5439010);
        observations.push({projected, selected, grouped, hours, calendar, weeks, cursors});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date truncation, DST bins, week boundaries, writes and cursor variables passed');
