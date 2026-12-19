// Real driver commands, cursor continuations, writes and ordinary partial indexes.
import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const uri of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const options = {directConnection: true, retryWrites: false};
        if (strict) options.serverApi = {version: ServerApiVersion.v1, strict: true};
        const client = new MongoClient(`mongodb://${uri}`, options);
        await client.connect();
        const db = client.db('driver_geo_probe');
        try {
            const rows = db.collection('places');
            const point = coordinates => ({type: 'Point', coordinates});
            const within = {loc: {$geoWithin: {$box: [[0, 0], [4, 4]]}}};
            const dateLine = {loc: {$geoIntersects: {$geometry: {
                type: 'Polygon', coordinates: [[[175, -5], [-175, -5], [-175, 5], [175, 5], [175, -5]]],
            }}}};
            await rows.insertMany([
                {_id: 1, loc: [2, 3]}, {_id: 2, loc: point([1, 2])},
                {_id: 3, loc: point([-179, 0])}, {_id: 4, loc: [179, 0]},
                {_id: 5, loc: [[0, 10], [3, 4]]}, {_id: 6, loc: [30, 20]},
            ]);
            const ids = cursor => cursor.map(doc => doc._id).toArray();
            assert.deepEqual(await ids(rows.find(within).sort({_id: 1}).batchSize(1)), [1, 2, 5]);
            assert.deepEqual(await ids(rows.aggregate([{$match: dateLine}, {$sort: {_id: 1}}], {batchSize: 1})), [3, 4]);
            assert.equal((await rows.updateMany(dateLine, {$set: {wrap: true}})).modifiedCount, 2);
            assert.equal(await rows.countDocuments({wrap: true}), 2);
            const name = await rows.createIndex({wrap: 1}, {name: 'inside', partialFilterExpression: within});
            assert.equal(await rows.countDocuments({}, {hint: name}), 3);
            await rows.updateOne({_id: 3}, {$set: {loc: [3, 3]}});
            assert.equal(await rows.countDocuments({}, {hint: name}), 4);
            await assert.rejects(rows.find({loc: {$geoIntersects: {$geometry: point([181, 0])}}}).toArray(),
                error => error.code === 2);
            assert.equal((await rows.deleteMany(within)).deletedCount, 4);
            assert.equal(await rows.countDocuments({}), 2);
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
