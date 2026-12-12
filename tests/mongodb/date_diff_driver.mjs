import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_diff_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, start: new Date('2024-01-31T12:00:00Z'), end: new Date('2024-02-01T11:59:59.999Z'), tz: 'UTC'},
            {_id: 1, start: new Date('2024-03-09T17:00:00Z'), end: new Date('2024-03-10T16:00:00Z'), tz: 'America/New_York'},
            {_id: 2, start: new Date('2024-11-02T16:00:00Z'), end: new Date('2024-11-03T17:00:00Z'), tz: 'America/New_York'},
            {_id: 3, start: new Date(-1), end: new Date(1), tz: 'UTC'},
            {_id: 4, start: null, end: new Date(0), tz: 'UTC'},
        ]);
        const base = {startDate: '$start', endDate: '$end', unit: 'day', timezone: '$tz'};
        const expression = {$dateDiff: base};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), [1, 1, 1, 1, null]);
        const selected = await rows.find({$expr: {$eq: [expression, 1]}}, {projection: {r: expression}}).sort({_id: 1}).toArray();
        assert.deepEqual(selected, projected.slice(0, 4));
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const grouped = await rows.aggregate([{$sort: {_id: 1}}, {$group: {_id: null, r: {$push: expression}}}]).toArray();
        assert.deepEqual(grouped, [{_id: null, r: [1, 1, 1, 1, null]}]);
        const elapsed = await rows.aggregate([{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateDiff: {...base, unit: 'hour'}}}}]).toArray();
        assert.deepEqual(elapsed.map(row => row.r), [23, 25]);
        const calendar = await rows.aggregate([{$match: {_id: 0}}, {$project: {_id: 0,
            reverse: {$dateDiff: {...base, startDate: '$end', endDate: '$start'}},
            mapped: {$map: {input: ['month', 'week', 'day'], as: 'unit', in: {$dateDiff: {...base, unit: '$$unit'}}}},
            bound: {$let: {vars: {unit: 'hour'}, in: {$dateDiff: {...base, unit: '$$unit'}}}},
        }}]).toArray();
        assert.deepEqual(calendar, [{reverse: -1, mapped: [1, 0, 1], bound: 23}]);
        const weeks = await rows.aggregate([{$match: {_id: 1}}, {$project: {_id: 0,
            sunday: {$dateDiff: {...base, unit: 'week', startOfWeek: 'SUN'}},
            monday: {$dateDiff: {...base, unit: 'week', startOfWeek: 'Monday'}},
        }}]).toArray();
        assert.deepEqual(weeks, [{sunday: 1, monday: 0}]);
        const pipeline = [{$match: {_id: {$in: [1, 2]}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateDiff: {...base, unit: '$$unit'}}}}];
        const first = rows.aggregate(pipeline, {let: {unit: 'day'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {unit: 'hour'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [1, 23, 1, 25]);
        await first.close(); await second.close();
        const original = await rows.findOne({_id: 0});
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {before: true}},
            {$set: {r: {$dateDiff: {...base, endDate: true}}}}]), error => error.code === 5166307);
        assert.deepEqual(await rows.findOne({_id: 0}), original);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateDiff: {
            startDate: new Date(0), unit: 'day'}}}}]).toArray(), error => error.code === 5166304);
        observations.push({projected, selected, grouped, elapsed, calendar, weeks, cursors});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date differences, DST, week boundaries, writes and cursor variables passed');
