// Rebuild physical indexes with open cursors and check catalog and write semantics.
import assert from 'node:assert/strict';
import {MongoClient, ServerApiVersion} from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    const options = {directConnection: true, retryWrites: false};
    const client = new MongoClient(`mongodb://${address}`, options);
    const strict = new MongoClient(`mongodb://${address}`, {
        ...options, serverApi: {version: ServerApiVersion.v1, strict: true},
    });
    await client.connect();
    const db = client.db('driver_reindex');
    const rows = db.collection('items');
    const command = {reIndex: 'items'};
    const identity = async () => (await db.listCollections({name: 'items'}).next()).info.uuid;
    try {
        await db.dropDatabase();
        await assert.rejects(db.command(command), e => e.code === 26);
        await rows.insertMany(Array.from({length: 19}, (_, i) => ({_id: i, token: i + 1, tags: [i, i + 1]})));
        await rows.createIndex({token: 1}, {unique: true, name: 'byToken'});
        await rows.createIndex({tags: 1}, {name: 'byTag'});
        const old = await identity();
        const before = await rows.listIndexes().toArray();
        const expected = before.map(item => item.name);
        const indexed = rows.find({}, {hint: 'byToken', batchSize: 1});
        const primary = rows.find({}, {hint: '_id_', batchSize: 1});
        const natural = rows.find({}, {hint: {$natural: 1}, batchSize: 1});
        for (const cursor of [indexed, primary, natural]) assert.equal((await cursor.next())._id, 0);
        const reply = await db.command({...command, comment: 'reindex probe'});
        assert.equal(reply.nIndexesWas, 3);
        assert.equal(reply.nIndexes, 3);
        assert.deepEqual(reply.indexes.map(item => item.name), expected);
        assert.deepEqual(await identity(), old);
        assert.deepEqual(await rows.listIndexes().toArray(), before);
        await assert.rejects(indexed.next(), e => e.code === 175 && e.message.includes('byToken'));
        await assert.rejects(primary.next(), e => e.code === 175 && e.message.includes('_id_'));
        assert.equal((await natural.toArray()).length, 18);
        await assert.rejects(rows.insertOne({_id: 44, token: 6}), e => e.code === 11000);
        await assert.rejects(strict.db(db.databaseName).command(command), e => e.code === 323);
        await assert.rejects(db.command({setIndexCommitQuorum: 'items', indexNames: ['byToken'],
            commitQuorum: 'majority'}), e => e.code === 27);
        await rows.updateOne({token: 10}, {$set: {tags: [11, 12]}});
        assert.deepEqual((await rows.find({tags: 11}, {hint: 'byTag'}).sort({_id: 1}).toArray()).map(row => row._id),
            [9, 10, 11]);
        await rows.deleteOne({_id: 11});
        await db.command(command);
        assert.equal(await rows.countDocuments({}), 18);
        assert.equal((await db.command({validate: 'items', full: true})).valid, true);
        assert.deepEqual(await identity(), old);
    } finally {
        await db.dropDatabase();
        await client.close();
        await strict.close();
    }
}
console.log('Node reIndex catalog, cursors, quorum and key maintenance passed');
