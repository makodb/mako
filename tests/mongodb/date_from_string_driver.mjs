import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_from_string_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, text: '2024-03-10T01:30:00.123', tz: 'America/New_York', fallback: 'invalid'},
            {_id: 1, text: '2024-03-10T02:30:00.123', tz: 'America/New_York', fallback: 'invalid'},
            {_id: 2, text: null, tz: 'UTC', fallback: 'invalid'},
            {_id: 3, text: '2024-02-30', tz: 'UTC', fallback: {reason: 'invalid date'}},
            {_id: 4, text: '2020-01-02T03:04:05Z', tz: 'UTC', fallback: 'invalid'},
        ]);
        const expression = {$dateFromString: {dateString: '$text', timezone: '$tz', onError: '$fallback', onNull: 'missing'}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), [new Date('2024-03-10T06:30:00.123Z'), new Date('2024-03-10T07:30:00.123Z'), 'missing', {reason: 'invalid date'}, new Date('2020-01-02T03:04:05Z')]);
        const selected = await rows.find({$expr: {$eq: [expression, new Date('2024-03-10T07:30:00.123Z')]}}, {projection: {r: expression}}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const pipeline = [{$match: {_id: {$lt: 2}}}, {$sort: {_id: 1}}, {$project: {r: {$dateFromString: {dateString: '$text', timezone: '$$zone'}}}}];
        const first = rows.aggregate(pipeline, {let: {zone: 'UTC'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {zone: 'America/New_York'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), [new Date('2024-03-10T01:30:00.123Z'), new Date('2024-03-10T06:30:00.123Z'), new Date('2024-03-10T02:30:00.123Z'), new Date('2024-03-10T07:30:00.123Z')]);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$limit: 1}, {$project: {_id: 0,
            mapped: {$map: {input: ['2020-02-29', '2019-02-29', null], as: 's', in: {$dateFromString: {dateString: '$$s', format: '%Y-%m-%d', onError: 'bad', onNull: 'none'}}}},
            iso: {$dateFromString: {dateString: '2020-53-7', format: '%G-%V-%u'}},
            local: {$let: {vars: {zone: '+05:30'}, in: {$dateFromString: {dateString: '$text', timezone: '$$zone'}}}},
        }}]).toArray();
        assert.deepEqual(bound[0].mapped, [new Date('2020-02-29T00:00:00Z'), 'bad', 'none']);
        assert.equal(bound[0].iso.getTime(), new Date('2021-01-03T00:00:00Z').getTime());
        assert.equal(bound[0].local.getTime(), new Date('2024-03-09T20:00:00.123Z').getTime());
        const bad = await rows.findOne({_id: 3});
        await assert.rejects(rows.updateOne({_id: 3}, [{$set: {before: true}}, {$set: {r: {$dateFromString: {dateString: '$text'}}}}]), error => error.code === 241);
        assert.deepEqual(await rows.findOne({_id: 3}), bad);
        await assert.rejects(rows.aggregate([{$project: {r: {$dateFromString: {dateString: '$text', format: '%Q', onError: 'bad'}}}}]).toArray(), error => error.code === 18536);
        await assert.rejects(rows.aggregate([{$project: {r: {$dateFromString: {dateString: '@9223372036854.775808', onError: 'bad'}}}}]).toArray(), error => error.code === 159);
        await assert.rejects(rows.aggregate([{$group: {_id: {$dateFromString: {dateString: '$text'}}}}]).toArray(), error => error.code === 241);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateFromString: {timezone: 'UTC'}}}}]).toArray(), error => error.code === 40542);
        observations.push({projected, selected, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date string formats, fallbacks, DST, writes and cursor variables passed');
