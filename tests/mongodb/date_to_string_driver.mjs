import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        directConnection: true, retryWrites: false,
        serverApi: {version: ServerApiVersion.v1, strict: true, deprecationErrors: true},
    });
    await client.connect();
    const db = client.db('date_to_string_node');
    try {
        const rows = db.collection('rows');
        await rows.insertMany([
            {_id: 0, date: new Date('2024-03-10T06:30:00.123Z'), tz: 'America/New_York'},
            {_id: 1, date: new Date('2024-03-10T07:30:00.123Z'), tz: 'America/New_York'},
            {_id: 2, date: null, tz: 'UTC'},
            {_id: 3, date: new Date('2021-01-03T00:00:00.000Z'), tz: 'UTC'},
            {_id: 4, date: new Date(-1), tz: '+05:30'},
        ]);
        const expression = {$dateToString: {date: '$date', timezone: '$tz',
            format: '%Y-%m-%dT%H:%M:%S.%L %z (%Z)', onNull: {reason: 'missing'}}};
        const projected = await rows.aggregate([{$sort: {_id: 1}}, {$project: {r: expression}}], {batchSize: 1}).toArray();
        assert.deepEqual(projected.map(row => row.r), [
            '2024-03-10T01:30:00.123 -0500 (-300)',
            '2024-03-10T03:30:00.123 -0400 (-240)', {reason: 'missing'},
            '2021-01-03T00:00:00.000 +0000 (0)', '1970-01-01T05:29:59.999 +0530 (330)',
        ]);
        const selected = await rows.find({$expr: {$eq: [expression, projected[1].r]}}, {projection: {r: expression}}).toArray();
        assert.deepEqual(selected, [projected[1]]);
        assert.equal((await rows.updateMany({}, [{$set: {r: expression}}])).modifiedCount, 5);
        assert.deepEqual(await rows.find({}, {projection: {r: 1}}).sort({_id: 1}).toArray(), projected);
        const group = await rows.aggregate([{$match: {_id: {$lt: 2}}}, {$sort: {_id: 1}},
            {$group: {_id: null, dynamic: {$push: {$dateToString: {date: '$date', timezone: '$tz'}}},
                constant: {$push: {$dateToString: {date: '$date', timezone: 'America/New_York'}}}}}]).toArray();
        assert.deepEqual(group, [{_id: null,
            dynamic: ['2024-03-10T01:30:00.123Z', '2024-03-10T03:30:00.123Z'],
            constant: ['2024-03-10T01:30:00.123', '2024-03-10T03:30:00.123']}]);
        const pipeline = [{$match: {_id: {$lt: 2}}}, {$sort: {_id: 1}},
            {$project: {r: {$dateToString: {date: '$date', timezone: '$$zone'}}}}];
        const first = rows.aggregate(pipeline, {let: {zone: 'UTC'}, batchSize: 1});
        const second = rows.aggregate(pipeline, {let: {zone: 'America/New_York'}, batchSize: 1});
        const cursors = [await first.next(), await second.next(), await first.next(), await second.next()];
        assert.deepEqual(cursors.map(row => row.r), ['2024-03-10T06:30:00.123Z',
            '2024-03-10T01:30:00.123', '2024-03-10T07:30:00.123Z', '2024-03-10T03:30:00.123']);
        await first.close(); await second.close();
        const bound = await rows.aggregate([{$match: {_id: 3}}, {$project: {_id: 0,
            mapped: {$map: {input: ['$date', null], as: 'date', in: {$dateToString: {
                date: '$$date', format: '%b/%B|%G-%V-%u|%U|%j|%w', onNull: 'none'}}}},
            local: {$let: {vars: {zone: '+05:30'}, in: {$dateToString: {date: '$date', timezone: '$$zone'}}}},
        }}]).toArray();
        assert.deepEqual(bound, [{mapped: ['Jan/January|2020-53-7|01|003|1', 'none'], local: '2021-01-03T05:30:00.000'}]);
        const original = await rows.findOne({_id: 3});
        await assert.rejects(rows.updateOne({_id: 3}, [{$set: {before: true}},
            {$set: {r: {$dateToString: {date: '$date', format: '%Q'}}}}]), error => error.code === 18536);
        assert.deepEqual(await rows.findOne({_id: 3}), original);
        await assert.rejects(rows.aggregate([{$match: {_id: 2}}, {$project: {r: {$dateToString: {
            date: '$date', format: false, onNull: 'none'}}}}]).toArray(), error => error.code === 18533);
        await assert.rejects(rows.aggregate([{$group: {_id: {$dateToString: {date: '$date', format: false}}}}]).toArray(), error => error.code === 4997902);
        await assert.rejects(db.collection('empty').aggregate([{$project: {r: {$dateToString: {timezone: 'UTC'}}}}]).toArray(), error => error.code === 18628);
        const edge = db.collection('edge');
        await edge.insertOne({_id: 0, date: new Date('+010000-01-01T00:00:00.000Z')});
        await assert.rejects(edge.aggregate([{$project: {r: {$dateToString: {date: '$date'}}}}]).toArray(), error => error.code === 18537);
        assert.deepEqual(await edge.aggregate([{$group: {_id: null, r: {$first: {$dateToString: {date: '$date'}}}}}]).toArray(), [{_id: null, r: null}]);
        observations.push({projected, selected, group, cursors, bound});
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node date formatting, DST offsets, ISO weeks, writes and cursor variables passed');
