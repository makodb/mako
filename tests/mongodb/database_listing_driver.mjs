import assert from 'node:assert/strict';
import {MongoClient, MongoServerError} from 'mongodb';

const observations = [];
for (const address of JSON.parse(process.argv[2])) {
    const client = new MongoClient(`mongodb://${address}`, {directConnection: true, retryWrites: false,
        serverApi: {version: '1', strict: true, deprecationErrors: true}});
    await client.connect();
    const names = ['database_listing_node_a', 'database_listing_node_b'];
    const filter = {name: {$in: names}};
    try {
        for (const name of names) await client.db(name).dropDatabase();
        await client.db(names[0]).createCollection('rows');
        await client.db(names[1]).collection('rows').insertOne({_id: 1});
        const admin = client.db().admin();
        const listed = await admin.listDatabases({filter, nameOnly: true, authorizedDatabases: false});
        assert.deepEqual(listed.databases.map(row => row.name).sort(), names);
        assert.ok(listed.databases.every(row => Object.keys(row).join() === 'name'));
        const measured = await admin.listDatabases({filter, nameOnly: false});
        assert.equal(measured.totalSize, measured.databases.reduce((size, row) => size + row.sizeOnDisk, 0));
        assert.equal(measured.totalSizeMb, Math.floor(measured.totalSize / (1024 * 1024)));
        assert.ok(measured.databases.every(row => row.sizeOnDisk >= 0 && row.empty === false));
        let failure;
        try { await admin.listDatabases({filter: {$where: 'return true'}}); }
        catch (error) { failure = error; }
        assert.ok(failure instanceof MongoServerError);
        assert.equal(failure.code, 2);
        await client.db(names[1]).collection('rows').drop();
        const remaining = await admin.listDatabases({filter, nameOnly: true});
        assert.deepEqual(remaining.databases, [{name: names[0]}]);
        observations.push([listed.databases.sort((a, b) => a.name.localeCompare(b.name)), failure.message, remaining.databases]);
    } finally {
        for (const name of names) await client.db(name).dropDatabase();
        await client.close();
    }
}
assert.deepEqual(observations[0], observations[1]);
console.log('Node listDatabases options, metrics, filters and database removal passed');
