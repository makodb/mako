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
        for (const filter of [{_id:4},{_id:{$eq:4}},{$and:[{_id:4}]},{$or:[{_id:4}]},{_id:{$in:[4]}}]) {
            const point=await db.collection('rows').find(filter).explain('executionStats');
            assert.equal(point.executionStats.executionStages.stage,'EXPRESS_IXSCAN');
            assert.equal(point.executionStats.nReturned,1);
            assert.equal(point.executionStats.totalDocsExamined,1);
            assert.equal(point.executionStats.totalKeysExamined,1);
            const projected=await db.collection('rows').find(filter).project({_id:0,a:1}).explain('executionStats');
            assert.equal(projected.executionStats.nReturned,1);
            assert.equal(projected.executionStats.totalDocsExamined,1);
            assert.equal(projected.executionStats.totalKeysExamined,1);
            if (filter._id!==4) {
                const fetch=projected.executionStats.executionStages.inputStage;
                assert.equal(fetch.stage,'FETCH');
                assert.equal(fetch.inputStage.stage,'IXSCAN');
                assert.deepEqual(fetch.inputStage.indexBounds,{_id:['[4, 4]']});
            }
        }
        for (const direction of [1,-1]) {
            const indexed=await db.collection('rows').find({_id:{$gte:3,$lt:10}},{session})
                .hint('_id_').sort({_id:direction}).skip(2).limit(3).explain('executionStats');
            const stats=indexed.executionStats;
            assert.equal(stats.nReturned,3);
            assert.equal(stats.totalDocsExamined,3);
            assert.equal(stats.totalKeysExamined,5);
            const scan=stats.executionStages.inputStage.inputStage.inputStage;
            assert.equal(scan.stage,'IXSCAN');
            assert.equal(scan.direction,direction===1?'forward':'backward');
            assert.deepEqual(scan.indexBounds,{_id:[direction===1?'[3, 10)':'(10, 3]']});
            result.push([stats.nReturned,stats.totalKeysExamined,scan.direction,scan.indexBounds]);
        }
        const skipped=await db.collection('rows').find({_id:{$eq:4}}).skip(1).explain('executionStats');
        assert.equal(skipped.executionStats.nReturned,0);
        assert.equal(skipped.executionStats.totalDocsExamined,0);
        assert.equal(skipped.executionStats.totalKeysExamined,1);
        const sorted=await db.collection('rows').find({a:1},{session})
            .hint({$natural:1}).sort({a:1,_id:-1}).skip(1).limit(2).project({_id:0,a:1})
            .explain('executionStats');
        assert.equal(sorted.executionStats.nReturned,2);
        assert.equal(sorted.executionStats.totalDocsExamined,17);
        const sort=sorted.executionStats.executionStages.inputStage.inputStage;
        assert.equal(sort.stage,'SORT');
        assert.equal(sort.limitAmount,3);
        assert.equal(sort.nReturned,3);
        assert.equal(sort.inputStage.nReturned,6);
        assert.equal(sort.usedDisk,false);
        result.push([sort.stage,sort.limitAmount,sort.nReturned,sort.inputStage.nReturned]);
        const early=await db.collection('rows').find({a:1},{session})
            .hint({$natural:1}).sort({a:1}).skip(1).project({_id:0,a:1})
            .explain('executionStats');
        const earlySort=early.executionStats.executionStages.inputStage;
        assert.equal(early.executionStats.nReturned,5);
        assert.equal(earlySort.stage,'SORT');
        assert.ok(earlySort.inputStage.stage.startsWith('PROJECTION_'));
        assert.equal(earlySort.inputStage.nReturned,6);
        assert.equal(earlySort.inputStage.inputStage.stage,'COLLSCAN');
        result.push([early.executionStats.nReturned,earlySort.nReturned,earlySort.inputStage.nReturned]);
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
console.log('Node find explain scans, blocking sorts, counters, errors, sessions and Stable API passed');
