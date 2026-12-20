import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {MongoClient, BSON} from 'mongodb';

const inventory = JSON.parse(readFileSync(new URL('command_discovery.json', import.meta.url), 'utf8')).direct;
const results=[];
for (const [index,address] of JSON.parse(process.argv[2]).entries()) {
    const client=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false,monitorCommands:true,maxPoolSize:1});
    const requests=[];
    client.on('commandStarted',event=>requests.push({name:event.commandName,command:event.command}));
    await client.connect();
    const session=client.startSession();
    const result=[];
    try {
        for (const method of ['buildInfo','serverInfo']) {
            const info=await client.db('admin').admin()[method]();
            assert.equal(info.maxBsonObjectSize,16*1024*1024);
            assert.equal(info.bits,64);
            assert.equal(info.versionArray[0],8);
            if (index===0) {
                assert.match(info.version,/^8\.0\.0-mako-/);
                assert.deepEqual(info.storageEngines,['sto-rocksdb']);
                assert.equal(info.javascriptEngine,'QuickJS');
                assert.match(info.buildEnvironment.rustc,/^rustc /);
            } else {
                assert.equal(info.version,'8.0.38');
                assert.ok(info.storageEngines.includes('wiredTiger'));
            }
            result.push([method,info.bits,info.maxBsonObjectSize,info.versionArray.slice(0,2)]);
        }
        for (const showPrivileges of [false,true,1]) {
            const reply=await client.db('sample').command({connectionStatus:1,showPrivileges},{session});
            const auth={authenticatedUsers:[],authenticatedUserRoles:[]};
            if (showPrivileges) auth.authenticatedUserPrivileges=[];
            assert.deepEqual(reply,{authInfo:auth,ok:1});
            result.push(reply);
        }
        const request=requests.findLast(event=>event.name==='connectionStatus').command;
        assert.deepEqual(BSON.serialize(request.lsid),BSON.serialize(session.id));
        assert.equal(request.txnNumber,undefined);
        const listing=await client.db('sample').command({listCommands:1},{session});
        assert.deepEqual(Object.keys(listing),['commands','ok']);
        assert.equal(listing.ok,1);
        assert.equal(listing.commands.find.help,'query for documents');
        assert.deepEqual(listing.commands.find.apiVersions,['1']);
        assert.deepEqual(listing.commands.listCommands.apiVersions,[]);
        if (index===0) {
            assert.equal(listing.commands.createUser.requiresAuth,true);
            const expected = [...inventory.listed];
            if (listing.commands.refreshLogicalSessionCacheNow) expected.push('refreshLogicalSessionCacheNow');
            assert.deepEqual(Object.keys(listing.commands).sort(), expected.sort());
        }
        assert.deepEqual(listing.commands.collMod.apiVersions, ['1']);
        result.push(['replSetGetStatus','getDefaultRWConcern','shardingState'].map(name=>listing.commands[name]));
        const admin=client.db('admin');
        const directory=client.db('node_role_admin');
        const resource={db:directory.databaseName,collection:'events'};
        const role={role:'editor',db:directory.databaseName};
        try {
            await directory.command({createRole:'editor',privileges:[{resource,actions:['find']}],roles:[]},{session});
            await directory.command({grantPrivilegesToRole:'editor',
                privileges:[{resource,actions:['update','find']}]},{session});
            await directory.command({createRole:'supervisor',privileges:[],roles:[role]},{session});
            await assert.rejects(directory.command({grantRolesToRole:'editor',roles:['supervisor']},{session}),
                error=>error.code===49);
            const info=await directory.command({rolesInfo:'supervisor',showPrivileges:true},{session});
            assert.deepEqual(info.roles[0].inheritedPrivileges,[{resource,actions:['find','update']}]);
            assert.deepEqual(info.roles[0].inheritedRoles,[role]);
            result.push(info);
            await directory.command({createUser:'reports',pwd:'node-example-only',roles:[role],
                                     mechanisms:['SCRAM-SHA-256']},{session});
            const users=await directory.command({usersInfo:'reports',showPrivileges:true},{session});
            assert.deepEqual(users.users[0].inheritedPrivileges,info.roles[0].inheritedPrivileges);
            assert.deepEqual(users.users[0].mechanisms,['SCRAM-SHA-256']);
            assert.equal(users.users[0].credentials,undefined);
            await directory.command({updateUser:'reports',pwd:'node-example-only',
                                     mechanisms:['SCRAM-SHA-1','SCRAM-SHA-256']},{session});
            for (const mechanism of [undefined,'SCRAM-SHA-1','SCRAM-SHA-256']) {
                const login=new MongoClient(`mongodb://${address}`,{
                    directConnection:true,retryWrites:false,maxPoolSize:1,
                    auth:{username:'reports',password:'node-example-only'},
                    authSource:directory.databaseName,
                    ...(mechanism ? {authMechanism:mechanism} : {})
                });
                try {
                    const db=login.db(directory.databaseName);
                    const reply=await db.command({connectionStatus:1,showPrivileges:true});
                    assert.deepEqual(reply.authInfo.authenticatedUsers,[{user:'reports',db:db.databaseName}]);
                    assert.deepEqual(reply.authInfo.authenticatedUserRoles,[role]);
                    assert.deepEqual(reply.authInfo.authenticatedUserPrivileges,info.roles[0].inheritedPrivileges);
                    result.push(reply);
                    await db.command({logout:1});
                    assert.deepEqual((await db.command({connectionStatus:1})).authInfo.authenticatedUsers,[]);
                } finally { await login.close(); }
            }
            await directory.command({dropRole:'editor'},{session});
            const revoked=await directory.command({usersInfo:'reports',showPrivileges:true},{session});
            assert.deepEqual(revoked.users[0].roles,[]);
            assert.deepEqual(revoked.users[0].inheritedPrivileges,[]);
            const after=await directory.command({rolesInfo:'supervisor',showPrivileges:true},{session});
            assert.deepEqual(after.roles[0].roles,[]);
            assert.deepEqual(after.roles[0].inheritedPrivileges,[]);
            result.push(after);
            await admin.command({invalidateUserCache:1});
        } finally {
            await directory.command({dropAllUsersFromDatabase:1});
            await directory.command({dropAllRolesFromDatabase:1});
        }
        result.push(['setFeatureCompatibilityVersion','compactStructuredEncryptionData'].map(name=>listing.commands[name]));
        const features=await admin.command({getParameter:{showDetails:true},featureCompatibilityVersion:1},{session});
        assert.deepEqual(features.featureCompatibilityVersion,{
            value:{version:'8.0'},settableAtRuntime:false,settableAtStartup:false,
        });
        result.push(features);
        await assert.rejects(admin.command({setFeatureCompatibilityVersion:'8.0'},{session}),
            error=>error.code===7369100);
        assert.deepEqual(await admin.command({setFeatureCompatibilityVersion:'8.0',confirm:true},{session}),{ok:1});
        result.push(['getClusterParameter','setClusterParameter'].map(name=>listing.commands[name]));
        const readName='defaultMaxTimeMS';
        const config=client.db('config');
        const parametersCollection=config.collection('clusterParameters');
        const existed=await config.listCollections({name:'clusterParameters'},{nameOnly:true}).hasNext();
        const previous=await parametersCollection.findOne({_id:readName},{session});
        try {
            const options={readOperations:BSON.Decimal128.fromString('728.8')};
            assert.deepEqual(await admin.command({setClusterParameter:{[readName]:options}},{session}),{ok:1});
            const storedParameter=await parametersCollection.findOne({_id:readName},{session});
            assert.ok(storedParameter.clusterParameterTime instanceof BSON.Timestamp);
            assert.equal(storedParameter.readOperations.toString(),'728.8');
            const normalized=await admin.command({getClusterParameter:[readName,readName]},{session});
            const record={_id:readName,readOperations:729};
            assert.deepEqual(normalized,{clusterParameters:[record,record],ok:1});
            result.push(normalized);
        } finally {
            if (!existed) await parametersCollection.drop({session});
            else if (previous) await parametersCollection.replaceOne({_id:readName},previous,{session});
            else await parametersCollection.deleteOne({_id:readName},{session});
        }
        result.push(['hostInfo','serverStatus','top'].map(name=>listing.commands[name]));
        const initialStatus=await admin.command({serverStatus:1,none:true,connections:1,opcounters:1},{session});
        assert.deepEqual(Object.keys(initialStatus),['host','version','process','service','pid','uptime',
            'uptimeMillis','uptimeEstimate','localTime','connections','opcounters','ok']);
        const host=await admin.command({hostInfo:1},{session});
        assert.equal(host.system.hostname,initialStatus.host);
        const statusDB=client.db('driver_status');
        await statusDB.dropDatabase();
        try {
            const rows=statusDB.collection('items');
            await rows.insertMany([{_id:1},{_id:2},{_id:3}],{session});
            assert.equal((await rows.find({},{session,batchSize:1}).toArray()).length,3);
            const status=await admin.command({serverStatus:1,none:1,opcounters:1,metrics:{document:{deleted:false}}},{session});
            assert.equal(status.opcounters.insert-initialStatus.opcounters.insert,3);
            assert.equal(status.opcounters.getmore-initialStatus.opcounters.getmore,3);
            assert.equal(status.metrics.document.deleted,undefined);
            const usage=(await admin.command({top:1},{session})).totals['driver_status.items'];
            assert.equal(usage.insert.count,1);
            assert.equal(usage.queries.count,1);
            assert.equal(usage.getmore.count,3);
        } finally {
            await statusDB.dropDatabase();
        }
        result.push(['getLog','logRotate','rotateCertificates','shutdown','connPoolStats','dropConnections']
            .map(name=>listing.commands[name]));
        result.push(await admin.command({getLog:'*'},{session}));
        const pool=await admin.command({connPoolStats:1},{session});
        assert.equal(pool.totalInUse,0);
        assert.equal(pool.acquisitionWaitTimes.totalCount,0);
        result.push(pool);
        const peer=await admin.command({whatsmyuri:1},{session});
        assert.equal((await admin.command({dropConnections:1,hostAndPort:['localhost:27017']},{session})).ok,1);
        assert.deepEqual(await admin.command({whatsmyuri:1},{session}),peer);
        await assert.rejects(admin.command({dropConnections:1,hostAndPort:['host:0']},{session}),e=>e.code===9);
        await assert.rejects(client.db('sample').command({shutdown:1},{session}),e=>e.code===13);
        assert.equal((await admin.command({rotateCertificates:1,message:'driver check'},{session})).ok,1);
        assert.equal((await admin.command({logRotate:'server'},{session})).ok,1);
        const lines=await admin.command({getLog:'global'},{session});
        assert(lines.log.length>0 && lines.totalLinesWritten>=lines.log.length);
        assert.deepEqual(await client.db('admin').command({shardingState:1},{session}),{enabled:false,ok:1});
        await assert.rejects(client.db('admin').command({replSetGetStatus:1},{session}),error=>error.code===76);
        result.push(['find','dbHash','filemd5','getCmdLineOpts','listCommands','getMore','ping'].map(name=>listing.commands[name]));
        result.push(['killAllSessions','killAllSessionsByPattern'].map(name=>listing.commands[name]));
        result.push(listing.commands.validate);
        result.push(listing.commands.validateDBMetadata);
        const query={find:'rows',filter:{feature:1},$db:'driver_kill_probe'};
        for (const command of [
            {setQuerySettings:query,settings:{reject:true}},
            {removeQuerySettings:query},
            {configureQueryAnalyzer:'driver_kill_probe.rows',mode:'off'},
        ]) {
            result.push(listing.commands[Object.keys(command)[0]]);
            await assert.rejects(client.db('admin').command(command,{session}),error=>error.code===20);
        }
        for (const stage of [{$querySettings:{showDebugQueryShape:true}},{$queryStats:{}}]) {
            const shapes=await client.db('admin').aggregate([stage,{$facet:{items:[]}}],{session,batchSize:1}).toArray();
            assert.deepEqual(shapes,[{items:[]}]);
        }
        await assert.rejects(client.db('admin').aggregate([{$listSampledQueries:{}}],{session}).toArray(),
            error=>error.code===20);
        result.push(['planCacheClearFilters','planCacheListFilters','planCacheSetFilter']
            .map(name=>listing.commands[name]));
        const local=await client.db('admin').aggregate([
            {$listLocalSessions:{allUsers:true}},{$match:{'_id.id':session.id.id}},
        ],{session,batchSize:1}).toArray();
        assert.equal(local.length,1);
        assert.deepEqual(BSON.serialize({id:local[0]._id.id}),BSON.serialize(session.id));
        assert.ok(local[0].lastUse instanceof Date);
        const stored=client.db('config').collection('system.sessions');
        const filter={'_id.id':session.id.id};
        const listed=await stored.aggregate([{$listSessions:{}},{$match:filter}],{session}).toArray();
        assert.deepEqual(listed,await stored.find(filter,{session}).toArray());
        const rows=client.db('driver_kill_probe').collection('rows');
        await rows.insertMany([{_id:1},{_id:2}],{session});
        try {
            const db=client.db('driver_kill_probe');
            result.push(['createSearchIndexes','dropSearchIndex','updateSearchIndex']
                .map(name=>listing.commands[name]));
            for (const source of [rows,db,client]) {
                const stream=source.watch([],{session,showExpandedEvents:true});
                try {
                    await assert.rejects(stream.next(),error=>error.code===40573);
                } finally {
                    await stream.close();
                }
            }
            const model={name:'by_body',definition:{mappings:{dynamic:true}}};
            for (const operation of [
                ()=>rows.createSearchIndex(model,{session}),
                ()=>rows.updateSearchIndex(model.name,model.definition,{session}),
                ()=>rows.listSearchIndexes({session}).toArray(),
                ()=>rows.dropSearchIndex(model.name,{session}),
            ]) await assert.rejects(operation(),error=>error.code===31082);
            const [catalog]=await db.listCollections({name:'rows'},{session}).toArray();
            for (const scope of [db,client.db('admin')]) {
                const items=await scope.aggregate([
                    {$listClusterCatalog:{tracked:true,shards:true,balancingConfiguration:true}},
                    {$match:{ns:db.databaseName+'.rows'}},
                ],{session,batchSize:1}).toArray();
                assert.equal(items.length,1);
                const {name,...fields}=catalog;
                assert.deepEqual(items[0],{ns:db.databaseName+'.'+name,db:db.databaseName,
                    ...fields,sharded:false,tracked:false,shards:[]});
            }
            const checkMetadata=()=>db.command({
                validateDBMetadata:1, db:db.databaseName, collection:'rows',
                apiParameters:{version:'1',strict:true,deprecationErrors:true},
            },{session});
            assert.deepEqual((await checkMetadata()).apiVersionErrors,[]);
            await rows.createIndex({feature:1},{name:'optional',sparse:true,session});
            const indexStats=()=>rows.aggregate([
                {$indexStats:{}},{$sort:{name:1}},
            ],{session,batchSize:1}).toArray();
            const initial=await indexStats();
            assert.deepEqual(initial.map(row=>row.name),['_id_','optional']);
            assert.ok(initial.every(row=>row.accesses.ops===0 && row.accesses.since instanceof Date));
            await rows.findOne({_id:2},{session});
            await rows.findOne({feature:3},{hint:'optional',session});
            const statistics=await indexStats();
            for (const [i,row] of statistics.entries()) {
                assert.equal(row.accesses.ops,1);
                assert.deepEqual(row.accesses.since,initial[i].accesses.since);
                assert.equal(row.host,initial[i].host);
                assert.ok(row.host.length>0);
                result.push([row.name,row.key,row.spec]);
            }
            const metadata=await checkMetadata();
            assert.equal(metadata.apiVersionErrors[0].code,323);
            result.push(metadata);
            const checked=await db.command({validate:'rows'},{session});
            assert.deepEqual(checked.uuid,catalog.info.uuid);
            delete checked.uuid;
            result.push(checked);
            const listFilters=async()=> (await db.command({planCacheListFilters:'rows'},{session})).filters;
            assert.deepEqual(await listFilters(),[]);
            for (const [indexes,stage] of [[['unavailable'],'COLLSCAN'],[[{feature:1}],'FETCH']]) {
                await db.command({planCacheSetFilter:'rows',query:{feature:42},indexes},{session});
                assert.deepEqual(await listFilters(),[{query:{feature:42},sort:{},projection:{},indexes}]);
                const {queryPlanner}=await rows.find({feature:3},{hint:'absent',session}).explain('queryPlanner');
                assert.equal(queryPlanner.indexFilterSet,true);
                assert.equal(queryPlanner.winningPlan.stage,stage);
                if (stage==='FETCH') assert.equal(queryPlanner.winningPlan.inputStage.indexName,'optional');
                assert.deepEqual(await rows.find({feature:3},{hint:'absent',session}).toArray(),[]);
            }
            await db.command({planCacheClearFilters:'rows',query:{feature:1}},{session});
            assert.deepEqual(await listFilters(),[]);
            await rows.dropIndex('optional',{session});
            assert.deepEqual((await checkMetadata()).apiVersionErrors,[]);
            const competing={$and:[{$or:[{_id:{$gte:1,$lt:5}},{_id:{$gte:6,$lt:11}}]},
                {_id:{$lte:10}}]};
            const cached=()=>rows.aggregate([{$planCacheStats:{}}],{session,batchSize:1}).toArray();
            for (const active of [false,true]) {
                await rows.find(competing,{session}).toArray();
                const entries=await cached();
                assert.equal(entries.length,1);
                const entry=entries[0];
                assert.equal(entry.isActive,active);
                assert.ok(entry.timeOfCreation instanceof Date);
                assert.equal(entry.queryHash,entry.planCacheShapeHash);
                result.push([entry.createdFromQuery,entry.works,entry.candidatePlanScores]);
            }
            await db.command({planCacheClear:'rows'},{session});
            assert.deepEqual(await cached(),[]);
            for (const name of ['dbHash','dbhash']) {
                const checksums=await db.command({[name]:1,collections:['rows']},{session});
                assert.deepEqual(checksums.uuids.rows,catalog.info.uuid);
                result.push([checksums.md5,checksums.collections]);
            }
            for (const name of ['killAllSessions','killAllSessionsByPattern']) {
                const cursor=rows.find({},{session,batchSize:1});
                await cursor.next();
                assert.equal((await client.db('admin').command({[name]:[]},{session})).ok,1);
                await assert.rejects(cursor.next(),error=>error.code===43);
                assert.equal(await rows.countDocuments({},{session}),2);
                await cursor.close();
            }
        } finally {
            await rows.drop({session});
        }
        const startup=await client.db('admin').command({getCmdLineOpts:1},{session});
        assert.deepEqual(Object.keys(startup),['argv','parsed','ok']);
        assert.equal(startup.ok,1);
        assert.equal(startup.parsed.storage.dbPath,startup.argv[startup.argv.indexOf('--dbpath')+1]);
        assert.equal(startup.parsed.net.bindIp,'127.0.0.1');
        assert.equal(startup.parsed.net.port,index===0 ? 0 : Number(address.split(':').at(-1)));
        const settings={};
        startup.argv.forEach((arg,i)=>{
            if (arg==='--setParameter') {
                const [name,value]=startup.argv[i+1].split('=');
                settings[name]=value;
            }
        });
        assert.deepEqual(startup.parsed.setParameter??{},settings);
        const parameters=await client.db('admin').command({
            getParameter:{showDetails:true},allowDiskUseByDefault:1,maxSessions:1,enableTestCommands:1,
        },{session});
        assert.equal(parameters.enableTestCommands.value,settings.enableTestCommands==='true');
        assert.equal(parameters.maxSessions.value,Number(settings.maxSessions??1000000));
        assert.equal(parameters.allowDiskUseByDefault.settableAtRuntime,true);
        assert.equal(parameters.maxSessions.settableAtRuntime,false);
        const before=parameters.allowDiskUseByDefault.value;
        try {
            const changed=await client.db('admin').command({setParameter:1,allowDiskUseByDefault:!before},{session});
            assert.equal(changed.was,before);
            const current=await client.db('admin').command({getParameter:1,allowDiskUseByDefault:1},{session});
            assert.equal(current.allowDiskUseByDefault,!before);
        } finally {
            await client.db('admin').command({setParameter:1,allowDiskUseByDefault:before},{session});
        }
        await assert.rejects(client.db('sample').command({getCmdLineOpts:1},{session}),error=>error.code===13);
        let observedAddress;
        for (const database of ['admin','sample','other']) {
            const reply=await client.db(database).command({whatsmyuri:1},{session});
            assert.deepEqual(Object.keys(reply),['you','ok']);
            assert.equal(reply.ok,1);
            assert.match(reply.you,/^127\.0\.0\.1:\d+$/);
            observedAddress??=reply.you;
            assert.equal(reply.you,observedAddress);
            result.push({you:'<observed-client-address>',ok:reply.ok});
        }
        const other=new MongoClient(`mongodb://${address}`,{directConnection:true,retryWrites:false});
        try {
            const reply=await other.db('admin').command({whatsmyuri:1});
            assert.match(reply.you,/^127\.0\.0\.1:\d+$/);
            assert.notEqual(reply.you,observedAddress);
        } finally { await other.close(); }
        for (const [command,code] of [
            [{connectionStatus:1,showPrivileges:'bad'},14],
            [{connectionStatus:1,unknown:1},40415],
            [{connectionStatus:1,apiVersion:'1',apiStrict:true},323],
            [{buildInfo:1,apiVersion:'1',apiStrict:true},323],
            [{buildinfo:1,writeConcern:{w:1}},72],
            [{whatsmyuri:1,apiVersion:'1',apiStrict:true},323],
            [{listCommands:1,apiVersion:'1',apiStrict:true},323],
            [{getCmdLineOpts:1,apiVersion:'1',apiStrict:true},323],
            [{aggregate:1,pipeline:[{$listLocalSessions:{}}],cursor:{},apiVersion:'1',apiStrict:true},323],
            [{getParameter:1,maxSessions:1,apiVersion:'1',apiStrict:true},323],
            [{setParameter:1,allowDiskUseByDefault:true,apiVersion:'1',apiStrict:true},323],
        ]) {
            await assert.rejects(client.db('admin').command(command,{session}),error=>{
                assert.equal(error.code,code);
                result.push([error.code,error.codeName,error.message]);
                return true;
            });
        }
        session.startTransaction();
        await assert.rejects(client.db('admin').command({connectionStatus:1},{session}),error=>{
            assert.equal(error.code,263);
            result.push([error.code,error.codeName,error.message]);
            return true;
        });
        await session.abortTransaction();
    } finally {
        await session.endSession();
        await client.close();
    }
    results.push(result);
}
assert.deepEqual(results[0],results[1]);
console.log('Node command discovery, build information, connection identities, privileges, aliases, sessions and diagnostic errors passed');
