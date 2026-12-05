import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_from_parts_node');
    try {
        const rows = db.collection('rows');
        const base = {y: 2021, m: 3, d: 14, mi: 30, s: 0, ms: 123, tz: 'America/New_York'};
        await rows.insertMany([
            {_id: 0, ...base, h: 1}, {_id: 1, ...base, h: 2},
            {_id: 2, ...base, h: 0, y: null},
            {_id: 3, y: 2020, m: 13, d: 1, h: 0, mi: 0, s: 0, ms: 0, tz: 'UTC'},
        ]);
        const args = {year: '$y', month: '$m', day: '$d', hour: '$h', minute: '$mi', second: '$s', millisecond: '$ms', timezone: '$tz'};
        const expression = {$dateFromParts: args};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), [new Date('2021-03-14T06:30:00.123Z'), new Date('2021-03-14T07:30:00.123Z'), null, new Date('2021-01-01T00:00:00Z')]);
        const selected = await rows.find({$expr: {$eq: [{$hour: expression}, 7]}}, {projection: {r: expression}}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 4);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const pipeline = [{$sort: {_id: 1}}, {$project: {r: {$dateFromParts: {...args, timezone: '$$zone'}}}}];
        const first = rows.aggregate(pipeline, {let: {zone: 'UTC'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {zone: 'America/New_York'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [new Date('2021-03-14T01:30:00.123Z'), new Date('2021-03-14T06:30:00.123Z'), new Date('2021-03-14T02:30:00.123Z'), new Date('2021-03-14T07:30:00.123Z')]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: [2019, 2020], as: 'year', in: {$dateFromParts: {year: '$$year', month: 2, day: 29}}}},
            iso: {$dateFromParts: {isoWeekYear: 2020, isoWeek: 53, isoDayOfWeek: 7}},
            local: {$let: {vars: {zone: '+05:30'}, in: {$dateFromParts: {...args, timezone: '$$zone'}}}},
        }}]).toArray();
        assert.deepEqual(bound[0].mapped, [new Date('2019-03-01T00:00:00Z'), new Date('2020-02-29T00:00:00Z')]);
        assert.equal(bound[0].iso.getTime(), new Date('2021-01-03T00:00:00Z').getTime());
        assert.equal(bound[0].local.getTime(), new Date('2021-03-13T20:00:00.123Z').getTime());
        const bad = {_id: 4, y: 10000, m: 1, d: 1, h: 0, mi: 0, s: 0, ms: 0, tz: 'UTC'};
        await rows.insertOne(bad);
        await assert.rejects(rows.updateOne({_id: 4}, [{$set: {before: true}}, {$set: {r: expression}}]), error => error.code === 40523);
        assert.deepEqual(await rows.findOne({_id: 4}), bad);
        await assert.rejects(rows.aggregate([{$group: {_id: expression}}]).toArray(), error => error.code === 7157916);
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {r: {$dateFromParts: {...args, timezone: 'bad-zone'}}}}]), error => error.code === 40485);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateFromParts: {year: 2020, isoWeek: 1}}}}]).toArray(), error => typeof error.code === 'number');
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date construction, DST, ISO weeks, writes and cursor variables passed');
