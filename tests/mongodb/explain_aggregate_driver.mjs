import assert from 'node:assert/strict';
import { MongoClient, ServerApiVersion } from 'mongodb';

for (const address of JSON.parse(process.argv[2])) {
    for (const strict of [false, true]) {
        const client = new MongoClient(`mongodb://${address}`, {
            directConnection: true, retryWrites: false,
            serverApi: {version: ServerApiVersion.v1, strict},
        });
        const db = client.db('driver_explain_aggregate');
        try {
            await db.dropDatabase();
            const rows = db.collection('events');
            const sink = db.collection('sink');
            await rows.insertMany(Array.from({length: 24}, (_, _id) => ({
                _id, k: Math.floor(_id / 6), items: [_id, _id + 1],
            })));
            await sink.insertOne({_id: 'original'});
            const name = await rows.createIndex({k: 1});
            const used = async () => {
                const stats = await rows.aggregate([{$indexStats: {}}]).toArray();
                return stats.find(index => index.name === name).accesses.ops;
            };
            if (!strict) assert.equal(await used(), 0);
            const match = {$match: {k: 1}};
            const pipe = [match, {$skip: 2}, {$limit: 3}];
            const explained = await rows.aggregate(pipe).explain('executionStats');
            assert.equal(explained.queryPlanner.optimizedPipeline, true);
            assert.equal(explained.executionStats.totalKeysExamined, 5);
            assert.equal(explained.executionStats.totalDocsExamined, 3);
            assert.equal(explained.executionStats.nReturned, 3);
            assert.equal(explained.cursor, undefined);
            const inline = {aggregate: rows.collectionName, pipeline: pipe, explain: true};
            if (strict) {
                await assert.rejects(db.command(inline), {code: 323});
            } else {
                const response = await db.command(inline);
                assert.equal(response.executionStats, undefined);
                assert.equal(response.queryPlanner.winningPlan.stage, 'LIMIT');
            }
            const covered = await rows.aggregate([match, {$project: {k: 1, _id: 0}}]).explain('executionStats');
            assert.equal(covered.queryPlanner.winningPlan.stage, 'PROJECTION_COVERED');
            assert.equal(covered.executionStats.totalDocsExamined, 0);
            const trial = await rows.aggregate([match, {$sort: {_id: -1}}, {$limit: 2}])
                .explain('allPlansExecution');
            assert.equal(trial.queryPlanner.rejectedPlans.length, 1);
            assert.equal(trial.executionStats.allPlansExecution.length, 2);
            if (!strict) assert.equal(await used(), 0);
            const unwind = await rows.aggregate([match, {$unwind: '$items'}, {$limit: 3}])
                .explain('executionStats');
            assert.deepEqual(unwind.stages.map(stage => stage.nReturned), [2, 3, 3]);
            assert.equal(unwind.stages[0].$cursor.executionStats.nReturned, 6);
            for (const stage of [{$out: 'sink'}, {$merge: 'sink'}]) {
                const report = await rows.aggregate([match, stage]).explain('executionStats');
                assert.equal(report.stages.at(-1).nReturned, 0);
                assert.deepEqual(await sink.find().toArray(), [{_id: 'original'}]);
            }
            await assert.rejects(db.command({explain: {aggregate: 'events', pipeline: [], cursor: {},
                explain: false}}), {code: strict ? 323 : 9});
            if (!strict) {
                // Each residual pipeline opens a $cursor, even for queryPlanner.
                assert.equal(await used(), 3);
                await rows.aggregate([match, {$addFields: {z: 1}}]).explain('queryPlanner');
                assert.equal(await used(), 4);
                assert.deepEqual(await rows.aggregate([{$planCacheStats: {}}]).toArray(), []);
                assert.equal((await rows.aggregate(pipe).toArray()).length, 3);
                assert.equal(await used(), 5);
            }
            const documents = await db.aggregate([
                {$documents: [{n: 1}, {n: 2}, {n: 3}]}, {$limit: 2},
            ]).explain('executionStats');
            assert.deepEqual(documents.stages.map(stage => Object.keys(stage)[0]),
                ['$queue', '$project', '$unwind', '$replaceRoot', '$limit']);
            assert.deepEqual(documents.stages.map(stage => stage.nReturned), [1, 1, 2, 2, 2]);
            const stats = await rows.aggregate([{$collStats: {count: {}}}]).explain('executionStats');
            assert.equal(stats.stages[0].nReturned, 1);
            const indexes = rows.aggregate([{$indexStats: {}}, {$limit: 1}]);
            if (strict) {
                await assert.rejects(indexes.explain('executionStats'), {code: 323});
            } else {
                const scan = await indexes.explain('executionStats');
                assert.deepEqual(scan.stages.map(stage => stage.nReturned), [1, 1]);
            }
            const view = await db.createCollection('category', {viewOn: 'events', pipeline: [match]});
            const fromView = await view.find({}).limit(2).explain('executionStats');
            assert.equal(fromView.command.aggregate, 'events');
            assert.deepEqual(fromView.command.pipeline, [match, {$limit: 2}]);
            assert.deepEqual(fromView.command.collation, {locale: 'simple'});
            assert.equal(fromView.queryPlanner.namespace, db.databaseName + '.events');
            assert.equal(fromView.executionStats.nReturned, 2);
            const expanded = await view.aggregate([{$unwind: '$items'}]).explain('executionStats');
            assert.equal(expanded.command.aggregate, 'events');
            assert.deepEqual(expanded.stages.map(stage => stage.nReturned), [6, 12]);
            const viewPlan = explain => db.command({explain, verbosity: 'allPlansExecution'});
            const viewCount = await viewPlan({count: 'category', skip: 1, limit: -2});
            assert.deepEqual(viewCount.command.pipeline, [match, {$skip: 1}, {$limit: 2}, {$count: 'count'}]);
            const countStats = viewCount.stages[0].$cursor.executionStats;
            assert.equal(countStats.totalKeysExamined, 3);
            assert.equal(countStats.totalDocsExamined, 0);
            const values = await viewPlan({distinct: 'category', key: 'items.0'});
            assert.equal(values.command.aggregate, 'events');
            assert.deepEqual(values.stages.map(s => s.nReturned), [6, 6, 6, 1]);
            if (strict) {
                await assert.rejects(view.distinct('items.0'), {code: 323});
            } else {
                // A view collects the values with $addToSet. Its order is unspecified.
                const ids = await view.distinct('items.0');
                assert.deepEqual(ids.sort((a, b) => a - b), [6, 7, 8, 9, 10, 11]);
            }
            const group = {$group: {_id: '$k', n: {$sum: 1}}};
            const paired = await rows.aggregate([{$match: {k: 1, _id: {$gt: 3}}}, group])
                .explain('allPlansExecution');
            assert.equal(paired.explainVersion, '2');
            assert.equal(paired.queryPlanner.rejectedPlans.length, 1);
            assert.equal(paired.executionStats.allPlansExecution.length, 2);
            assert.equal(paired.executionStats.nReturned, 1);
            const grouped = await rows.aggregate([group]).explain('executionStats');
            assert.equal(grouped.explainVersion, '2');
            assert.equal(grouped.queryPlanner.winningPlan.queryPlan.stage, 'GROUP');
            assert.match(grouped.queryPlanner.winningPlan.slotBasedPlan.stages, /group/);
            assert.equal(grouped.executionStats.nReturned, 4);
            const limited = await rows.aggregate([group, {$limit: 2}]).explain('allPlansExecution');
            assert.equal(limited.stages[0].$cursor.executionStats.nReturned, 4);
            assert.deepEqual(limited.stages.map(stage => stage.nReturned), [2, 2]);
            const counted = await rows.aggregate([match, {$count: 'total'}]).explain('executionStats');
            const countedCursor = counted.stages[0].$cursor;
            assert.equal(countedCursor.queryPlanner.winningPlan.queryPlan.inputStage.stage, 'COUNT_SCAN');
            assert.equal(countedCursor.executionStats.totalKeysExamined, 6);
            assert.equal(countedCursor.executionStats.totalDocsExamined, 0);
            const classic = await rows.aggregate([{$unwind: '$items'}, group, {$limit: 2}])
                .explain('executionStats');
            const current = classic.stages.find(stage => stage.$group);
            assert.equal(current.nReturned, 2);
            assert.equal(current.usedDisk, false);
            assert.ok(current.maxAccumulatorMemoryUsageBytes.n > 0);
            assert.ok(current.totalOutputDataSizeBytes > 0);
            const branches = await rows.aggregate([{$facet: {
                head: [{$limit: 2}], total: [{$count: 'size'}],
            }}]).explain('executionStats');
            const facet = branches.stages[1].$facet;
            assert.equal(facet.head[0].nReturned, 2);
            assert.equal(facet.total[0].nReturned, 24);
            assert.equal(facet.total.at(-1).nReturned, 1);
            const walk = {$graphLookup: {
                from: 'events', startWith: '$k', connectToField: '_id', connectFromField: 'k',
                as: 'ancestors', maxDepth: 0,
            }};
            const joined = await rows.aggregate([walk, {$unwind: '$ancestors'}]).explain('executionStats');
            assert.equal(joined.stages[1].$graphLookup.unwinding.preserveNullAndEmptyArrays, false);
            assert.equal(joined.stages[1].nReturned, 24);
            const union = {$unionWith: 'events'};
            const appended = await rows.aggregate([union, match]).explain('allPlansExecution');
            const branch = appended.stages[1].$unionWith.pipeline[0].$cursor;
            assert.equal(branch.executionStats.nReturned, 6);
            assert.equal(branch.queryPlanner.namespace, db.databaseName + '.events');
            assert.equal(appended.stages[1].nReturned, 12);
            const stopped = await rows.aggregate([union, {$limit: 24}]).explain('executionStats');
            assert.deepEqual(stopped.stages[1].$unionWith.pipeline, []);
            const correlated = {$lookup: {
                from: 'events', let: {outer: '$k'}, as: 'matches',
                pipeline: [{$match: {$expr: {$eq: ['$k', '$$outer']}}}],
            }};
            const indexed = await rows.aggregate([correlated]).explain('executionStats');
            const foreign = indexed.stages[1];
            assert.equal(foreign.nReturned, 24);
            assert.equal(foreign.totalDocsExamined, 144);
            assert.equal(foreign.totalKeysExamined, 144);
            assert.equal(foreign.collectionScans, 0);
            assert.deepEqual(foreign.indexesUsed, [name]);
            const once = {$lookup: {from: 'events', pipeline: [{$limit: 4}], as: 'matches'}};
            const cached = await rows.aggregate([once]).explain('executionStats');
            assert.equal(cached.stages[1].totalDocsExamined, 4);
            assert.equal(cached.stages[1].collectionScans, 1);
            const selectedRows = await rows.aggregate([
                correlated, {$project: {size: {$size: '$matches'}}},
            ], {batchSize: 3}).toArray();
            assert.equal(selectedRows.length, 24);
            assert.ok(selectedRows.every(row => row.size === 6));
            const equals = (from, localField = 'k') => ({
                $lookup: {from, localField, foreignField: 'k', as: 'hits'},
            });
            for (const [target, allowDiskUse, strategy, docs, keys] of [
                ['events', true, 'IndexedLoopJoin', 168, 144],
                ['sink', true, 'HashJoin', 25, 0],
                ['sink', false, 'NestedLoopJoin', 48, 0],
                ['uncreated', true, 'NonExistentForeignCollection', 24, 0],
            ]) {
                const joined = await rows.aggregate([equals(target)], {allowDiskUse})
                    .explain('executionStats');
                const plan = joined.queryPlanner.winningPlan.queryPlan;
                assert.equal(plan.stage, 'EQ_LOOKUP');
                assert.equal(plan.strategy, strategy);
                assert.equal(plan.foreignCollection, db.databaseName + '.' + target);
                assert.equal(joined.executionStats.totalDocsExamined, docs);
                assert.equal(joined.executionStats.totalKeysExamined, keys);
                assert.equal(joined.executionStats.nReturned, 24);
                const inner = joined.executionStats.executionStages.inputStage;
                if (strategy === 'IndexedLoopJoin') {
                    assert.equal(plan.indexName, name);
                    assert.equal(inner.indexSeeks, 24);
                    assert.deepEqual(inner.indexesUsed, [name]);
                }
                if (strategy === 'HashJoin') {
                    assert.equal(inner.inputStage.stage, 'hash_lookup');
                    assert.equal(inner.inputStage.collectionScans, 2);
                }
            }
            const exactly = await rows.aggregate([equals('events'), {$limit: 7},
                {$project: {ids: '$hits._id'}}], {batchSize: 2}).toArray();
            assert.deepEqual(exactly.map(row => row.ids), Array.from({length: 7}, (_, i) =>
                Array.from({length: 6}, (_, j) => Math.floor(i / 6) * 6 + j)));
            for (const [operator, direction, ids] of [
                ['$first', 'forward', [0, 6, 12, 18]],
                ['$last', 'backward', [23, 17, 11, 5]],
            ]) {
                const byKey = [{$sort: {k: 1}}, {$group: {_id: '$k', id: {[operator]: '$_id'}}}];
                const plan = await rows.aggregate(byKey).explain('executionStats');
                const source = plan.stages[0].$cursor;
                const distinct = source.queryPlanner.winningPlan.inputStage;
                assert.equal(distinct.stage, 'DISTINCT_SCAN');
                assert.equal(distinct.direction, direction);
                assert.equal(source.executionStats.totalKeysExamined, 4);
                assert.equal(source.executionStats.totalDocsExamined, 4);
                assert.deepEqual(plan.stages[1].$groupByDistinctScan.newRoot, {_id: '$k', id: '$_id'});
                const selected = await rows.aggregate(byKey, {batchSize: 1}).toArray();
                assert.deepEqual(selected.map(row => row.id), ids);
            }
        } finally {
            await db.dropDatabase();
            await client.close();
        }
    }
}
console.log('Node aggregation explain, trials, dry runs, sources, views and Stable API passed');
