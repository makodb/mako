import assert from 'node:assert/strict';
import {MongoClient, ObjectId, Timestamp, ServerApiVersion} from 'mongodb';

const observations = [];
const unary = ['year', 'month', 'dayOfMonth', 'dayOfWeek', 'dayOfYear', 'hour',
    'minute', 'second', 'millisecond', 'week', 'isoDayOfWeek', 'isoWeek', 'isoWeekYear'];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_part_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, v: new Date('2021-03-14T06:59:59.123Z'), tz: 'America/New_York'},
            {_id: 1, v: new Date('2021-03-14T07:00:00.456Z'), tz: 'America/New_York'},
            {_id: 2, v: null, tz: 'UTC'},
            {_id: 3, v: new ObjectId('ffffffff0000000000000000'), tz: 'UTC'},
            {_id: 4, v: Timestamp.fromBits(7, 1), tz: 'UTC'},
        ]);
        const fields = Object.fromEntries(unary.map(name => [name, {['$' + name]: {date: '$v', timezone: '$tz'}}]));
        fields.parts = {$dateToParts: {date: '$v', timezone: '$tz'}};
        fields.iso = {$dateToParts: {date: '$v', timezone: '$tz', iso8601: true}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: fields}], {batchSize: 1}).toArray();
        assert.equal(projected[0].hour, 1);
        assert.equal(projected[1].hour, 3);
        assert.equal(projected[0].parts.millisecond, 123);
        assert.equal(projected[1].parts.millisecond, 456);
        assert.equal(projected[3].year, 1969);
        assert.equal(projected[4].second, 1);
        for (const name of [...unary, 'parts', 'iso']) assert.equal(projected[2][name], null);
        const selected = await rows.find({$expr: {$eq: [{$hour: {date: '$v', timezone: '$tz'}}, 3]}}, {projection: fields}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        assert.equal((await rows.updateMany({}, [{$set: fields}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {v: 0, tz: 0}}).sort({_id: 1}).toArray(), projected);
        const pipeline = [{$sort: {_id: 1}}, {$project: {r: {$hour: {date: '$v', timezone: '$$zone'}}}}];
        const first = rows.aggregate(pipeline, {let: {zone: 'UTC'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {zone: 'America/New_York'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [6, 1, 7, 3]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: [new Date(0), new Date('2021-01-01T00:00:00Z')], as: 'value', in: {$year: '$$value'}}},
            local: {$let: {vars: {zone: '+05:30'}, in: {$hour: {date: '$v', timezone: '$$zone'}}}},
        }}]).toArray();
        assert.deepEqual(bound[0].mapped, [1970, 2021]);
        assert.equal(bound[0].local, 12);
        await rows.insertOne({_id: 5, v: true, tz: 'UTC'});
        await assert.rejects(rows.updateOne({_id: 5}, [{$set: {before: true}}, {$set: {r: {$year: '$v'}}}]), error => error.code === 16006);
        assert.deepEqual(await rows.findOne({_id: 5}), {_id: 5, v: true, tz: 'UTC'});
        await assert.rejects(rows.aggregate([{$match: {_id: 5}}, {$group: {_id: {$year: '$v'}}}]).toArray(), error => error.code === 16006);
        await assert.rejects(rows.aggregate([{$group: {_id: {$year: '$v'}}}]).toArray(), error => error.code === 5157904);
        await assert.rejects(rows.updateOne({_id: 5}, [{$set: {r: {$year: {date: '$v', timezone: 'bad-zone'}}}}]), error => error.code === 16006);
        await assert.rejects(rows.updateOne({_id: 0}, [{$set: {r: {$year: {date: '$v', timezone: 'bad-zone'}}}}]), error => error.code === 40485);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateToParts: {unknown: 1}}}}]).toArray(), error => error.code === 40520);
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date parts, timezones, writes and cursor variables passed');
