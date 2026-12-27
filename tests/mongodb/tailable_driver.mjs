import assert from 'node:assert/strict';
import { MongoClient } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {
        retryWrites: false, directConnection: true, socketTimeoutMS: 15000,
    });
    const db = client.db('tailable_node');
    try {
        await db.dropDatabase();
        const events = await db.createCollection('events', {capped: true, size: 16384, max: 10});
        await events.insertMany([{_id: 90}, {_id: 20}]);
        const cursor = events.find({}, {tailable: true, awaitData: true, maxAwaitTimeMS: 60, batchSize: 1});
        try {
            assert.equal((await cursor.next())._id, 90);
            assert.equal((await cursor.next())._id, 20);
            const id = cursor.id;
            assert.equal(await cursor.tryNext(), null);
            assert.equal(cursor.closed, false);
            await events.insertOne({_id: 10});
            assert.equal((await cursor.next())._id, 10);
            assert.equal(cursor.id.toString(), id.toString());
        } finally {
            await cursor.close();
        }
        assert.equal(cursor.closed, true);
    } finally {
        await db.dropDatabase();
        await client.close();
    }
}
