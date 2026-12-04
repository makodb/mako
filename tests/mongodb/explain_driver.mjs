import assert from 'node:assert/strict';
import {MongoClient} from 'mongodb';

const results=[];
for (const address of JSON.parse(process.argv[2])) {
    const client=new MongoClient(`mongodb://${address}`,{
        directConnection:true,retryWrites:false,monitorCommands:true,serverApi:{version:'1',strict:true},
    });
    const commands=[];
    client.on('commandStarted',event=>commands.push(event));
    await client.connect();
    const session=client.startSession();
    const db=client.db('explain_driver');
    const result=[];
    try {
        await db.dropDatabase();
        await db.collection('rows').insertMany(Array.from({length:17},(_,i)=>({_id:i,a:i%3})));
        for (const verbosity of [undefined,'queryPlanner','executionStats','allPlansExecution']) {
            const reply=await db.collection('rows').find({a:1},{session})
                .hint({$natural:1}).skip(1).limit(2).batchSize(0).explain(verbosity);
            assert.equal(reply.ok,1);
            assert.equal(reply.explainVersion,'1');
            assert.equal(reply.queryPlanner.namespace,'explain_driver.rows');
            assert.deepEqual(reply.queryPlanner.parsedQuery,{a:{$eq:1}});
            assert.equal(reply.queryPlanner.winningPlan.isCached,false);
            assert.deepEqual(reply.queryPlanner.rejectedPlans,[]);
            assert.equal('executionStats' in reply,verbosity!=='queryPlanner');
            if (reply.executionStats) {
                const stats=reply.executionStats;
                assert.equal(stats.executionSuccess,true);
                assert.equal(stats.nReturned,2);
                assert.equal(stats.totalDocsExamined,8);
                assert.equal(stats.totalKeysExamined,0);
                assert.equal('allPlansExecution' in stats,verbosity===undefined || verbosity==='allPlansExecution');
                result.push([stats.executionSuccess,stats.nReturned,stats.totalDocsExamined,stats.totalKeysExamined]);
            } else result.push('queryPlanner');
            const sent=commands.findLast(event=>event.commandName==='explain').command;
            assert.ok(sent.lsid);
            assert.equal(sent.apiVersion,'1');
            assert.equal(sent.apiStrict,true);
        }
        const point=await db.collection('rows').find({_id:4}).explain('executionStats');
        assert.equal(point.executionStats.nReturned,1);
        assert.equal(point.executionStats.totalDocsExamined,1);
        assert.equal(point.executionStats.totalKeysExamined,1);
        const failed=await db.collection('rows').find({$expr:{$divide:['$a',0]}})
            .hint({$natural:1}).explain('executionStats');
        assert.equal(failed.ok,1);
        assert.equal(failed.executionStats.executionSuccess,false);
        assert.equal(failed.executionStats.errorCode,2);
        result.push([failed.executionStats.errorCode,failed.executionStats.errorMessage]);
        assert.equal(await db.collection('rows').countDocuments(),17);
    } finally {
        await db.dropDatabase();
        await session.endSession();
        await client.close();
    }
    results.push(result);
}
assert.deepEqual(results[0],results[1]);
console.log('Node find explain verbosity, counters, errors, sessions and Stable API passed');
