import assert from 'node:assert/strict';
import {MongoClient,ServerApiVersion,MongoClientBulkWriteError} from 'mongodb';

const observed=[];
for (const address of JSON.parse(process.argv[2])) {
    const client=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false,
        serverApi:{version:ServerApiVersion.v1,strict:true},monitorCommands:true});
    const commands=[];
    client.on('commandStarted',event=>commands.push(event.commandName));
    await client.connect();
    const a=client.db('bulk_driver_a'),b=client.db('bulk_driver_b');
    try {
        await a.dropDatabase();await b.dropDatabase();
        const result=await client.bulkWrite([
            {namespace:'bulk_driver_a.rows',name:'insertOne',document:{_id:1,n:1}},
            {namespace:'bulk_driver_b.rows',name:'insertOne',document:{_id:1,n:2}},
            {namespace:'bulk_driver_a.rows',name:'updateOne',filter:{_id:1},update:{$inc:{n:2}}},
            {namespace:'bulk_driver_b.rows',name:'replaceOne',filter:{_id:1},replacement:{n:8}},
            {namespace:'bulk_driver_a.rows',name:'updateOne',filter:{_id:2},update:{$set:{n:9}},upsert:true},
            {namespace:'bulk_driver_b.rows',name:'deleteOne',filter:{_id:1}},
        ],{verboseResults:true});
        assert.equal(result.insertedCount,2);assert.equal(result.matchedCount,2);
        assert.equal(result.modifiedCount,2);assert.equal(result.upsertedCount,1);
        assert.equal(result.deletedCount,1);assert.equal(result.insertResults.size,2);
        assert.equal(result.updateResults.get(4).upsertedId,2);
        const results=[result];
        for (const ordered of [true,false]) {
            let failure;
            try {
                await client.bulkWrite([
                    {namespace:'bulk_driver_a.rows',name:'insertOne',document:{_id:1}},
                    {namespace:'bulk_driver_b.rows',name:'insertOne',document:{_id:ordered?2:3}},
                    {namespace:'bulk_driver_a.rows',name:'updateMany',filter:{},update:{$inc:{n:1}}},
                ],{ordered,verboseResults:true});
            } catch(error) {failure=error;}
            assert.ok(failure instanceof MongoClientBulkWriteError);
            assert.equal(failure.writeErrors.get(0).code,11000);
            assert.equal(failure.partialResult.insertedCount,ordered?0:1);
            assert.equal(failure.partialResult.modifiedCount,ordered?0:2);
            results.push([...failure.writeErrors],failure.partialResult);
        }
        const summary=await client.bulkWrite([
            {namespace:'bulk_driver_a.rows',name:'updateMany',filter:{},update:{$inc:{n:1}}},
            {namespace:'bulk_driver_b.rows',name:'deleteMany',filter:{}},
        ]);
        assert.equal(summary.modifiedCount,2);assert.equal(summary.deletedCount,1);
        results.push(summary,await a.collection('rows').find().sort({_id:1}).toArray());
        await a.collection('rows').createIndex({n:1},{name:'n_idx'});
        const hinted=await client.bulkWrite([
            {namespace:'bulk_driver_a.rows',name:'updateMany',filter:{n:{$gte:0}},update:{$inc:{n:1}},hint:'n_idx'},
            {namespace:'bulk_driver_a.rows',name:'deleteMany',filter:{n:{$gt:10}},hint:{n:1}},
        ],{verboseResults:true});
        assert.equal(hinted.modifiedCount,2);assert.equal(hinted.deletedCount,1);
        results.push(hinted);
        let hintFailure;
        try {
            await client.bulkWrite([
                {namespace:'bulk_driver_a.rows',name:'updateMany',filter:{},update:{$inc:{n:1}},hint:'absent'},
                {namespace:'bulk_driver_a.rows',name:'updateMany',filter:{},update:{$set:{visited:true}},hint:{$natural:-1}},
            ],{ordered:false,verboseResults:true});
        } catch(error) {hintFailure=error;}
        assert.ok(hintFailure instanceof MongoClientBulkWriteError);
        assert.equal(hintFailure.writeErrors.get(0).code,2);
        assert.equal(hintFailure.partialResult.modifiedCount,1);
        results.push([...hintFailure.writeErrors],hintFailure.partialResult,await a.collection('rows').find().toArray());
        assert.equal(commands.filter(name=>name==='bulkWrite').length,6);
        observed.push(results);
    } finally {await a.dropDatabase();await b.dropDatabase();await client.close();}
}
assert.deepEqual(observed[0],observed[1]);
console.log('Node client bulkWrite sequences, mixed namespaces, index hints, detailed results and partial failures passed');
