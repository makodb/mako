# MongoDB 8.0 contract coverage

Snapshot `fcc1cd51ceaafe4a`. Regenerate with `coverage --matrix`.
These counts describe generated checks. A verdict for an individual target requires a separate run.

Of 161 command pages, 52 have a required successful reply, 106 lack a raw example and 3 were removed.
No command is certified complete.

## Deployment profiles

Standalone uses defaults. Configured uses explicit startup settings. Replica uses one voting member. Recovery histories require persistent storage and are included in the totals.

| Profile | Histories | With recovery | OP_MSG steps | C calls | Required C events | Optional C events |
|---|---|---|---|---|---|---|
| configured | 2 | 1 | 30 | 0 | 0 | 0 |
| replica | 104 | 0 | 698 | 561 | 292 | 2 |
| standalone | 286 | 7 | 1559 | 512 | 355 | 0 |

### Source questions

- `api.required` has 4 checks under review. The named InvalidOptions error did not pass the independent 8.0 source check. Keep the documented identity under review and enforce rejection and state preservation separately.
- `diagnostic.host_scope` has 1 check under review. The hostInfo page directs the caller to admin without defining enforcement. Mandatory rejection outside admin failed independent 8.0 validation. Preserve the probe pending explicit evidence of server behavior.
- `merge.inert_accept` has 1 check under review. The stage manual lists keepExisting and discard separately without specifying whether this combination is admissible. The independent MongoDB 8.0.38 check did not validate acceptance. Retain the prediction until authoritative documentation defines the pairing.
- `metadata.sparse` has 2 checks under review. The pinned 8.0 command manual excludes sparse but the independent strict creation check did not validate rejection. The separate strict hint rule remains mandatory.
- `capped.exempt` remains mandatory during review. The explicit capped collection exception to notablescan did not validate on an independent 8.0.38 check. Keep the documented filtered read mandatory pending further authoritative evidence.

### Wire rules

| Rule | configured | replica | standalone |
|---|---|---|---|
| `wire.body` | 30 | 698 | 1559 |
| `wire.bson` | 3 | 234 | 777 |
| `wire.checksum` | 0 | 0 | 1 |
| `wire.frame` | 30 | 698 | 1559 |
| `wire.optional` | 0 | 0 | 1 |
| `wire.sequence` | 0 | 13 | 45 |
| `wire.silence` | 0 | 0 | 8 |

## Command obligations

The profile columns count raw requests. **OK** and **Error** count required command outcomes. A successful command can include individual write errors. Silent writes and variable outcomes appear only in the profile counts. **C events** counts required command-started events separately.

**Options** counts supplied paths over candidate request options in recognized tables. A dash means no such rows were extracted. See `coverage --command NAME` for source positions and open paths. The categories come from the manual index.

### Administration Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `autoCompact` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `cloneCollectionAsCapped` | partial | 0 | 0 | 2 | 1 | 1 | 0 | 4/4 |
| `collMod` | partial | 0 | 11 | 11 | 21 | 1 | 12 | — |
| `compact` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `compactStructuredEncryptionData` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `convertToCapped` | partial | 0 | 0 | 1 | 1 | 0 | 0 | 3/3 |
| `create` | partial | 0 | 15 | 29 | 43 | 1 | 3 | 10/22 |
| `createIndexes` | partial | 0 | 9 | 55 | 60 | 3 | 6 | 10/24 |
| `currentOp` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `drop` | partial | 0 | 8 | 3 | 11 | 0 | 1 | 2/2 |
| `dropConnections` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `dropDatabase` | partial | 0 | 2 | 2 | 4 | 0 | 0 | 2/2 |
| `dropIndexes` | partial | 0 | 4 | 7 | 11 | 0 | 1 | 3/3 |
| `filemd5` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `fsync` | partial | 0 | 0 | 5 | 5 | 0 | 0 | 1/3 |
| `fsyncUnlock` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getAuditConfig` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getClusterParameter` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getDefaultRWConcern` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `getParameter` | partial | 20 | 0 | 37 | 56 | 1 | 0 | 2/2 |
| `killCursors` | partial | 0 | 29 | 5 | 34 | 0 | 18 | 2/2 |
| `killOp` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `listCollections` | partial | 0 | 18 | 28 | 46 | 0 | 9 | 4/4 |
| `listDatabases` | partial | 0 | 1 | 5 | 6 | 0 | 4 | 4/4 |
| `listIndexes` | partial | 0 | 6 | 43 | 49 | 0 | 5 | 2/2 |
| `logRotate` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `reIndex` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `removeQuerySettings` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `renameCollection` | partial | 0 | 1 | 1 | 2 | 0 | 0 | 2/4 |
| `rotateCertificates` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `setAuditConfig` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `setClusterParameter` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `setDefaultRWConcern` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `setFeatureCompatibilityVersion` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `setIndexCommitQuorum` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `setParameter` | partial | 6 | 0 | 20 | 22 | 4 | 0 | — |
| `setQuerySettings` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/7 |
| `setUserWriteBlockMode` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `shutdown` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |

### Aggregation Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `aggregate` | partial | 0 | 53 | 63 | 97 | 18 | 58 | 11/12 |
| `count` | partial | 0 | 1 | 8 | 8 | 1 | 0 | 8/8 |
| `distinct` | partial | 0 | 9 | 10 | 18 | 1 | 0 | 7/7 |
| `mapReduce` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/15 |

### Atlas Search

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `createSearchIndexes` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `dropSearchIndex` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `updateSearchIndex` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |

### Auditing Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `logApplicationMessage` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |

### Authentication Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `authenticate` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `logout` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |

### Diagnostic Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `buildInfo` | partial | 0 | 0 | 1 | 1 | 0 | 1 | — |
| `collStats` | partial | 0 | 0 | 18 | 18 | 0 | 0 | 1/1 |
| `connPoolStats` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `connectionStatus` | partial | 0 | 0 | 4 | 4 | 0 | 4 | 1/1 |
| `dataSize` | partial | 0 | 0 | 8 | 6 | 2 | 0 | 4/4 |
| `dbHash` | partial | 0 | 0 | 7 | 7 | 0 | 0 | 2/2 |
| `dbStats` | partial | 0 | 0 | 4 | 4 | 0 | 0 | 2/2 |
| `explain` | partial | 0 | 0 | 49 | 48 | 1 | 4 | 2/2 |
| `getCmdLineOpts` | partial | 0 | 0 | 1 | 1 | 0 | 1 | — |
| `getLog` | partial | 0 | 0 | 8 | 7 | 1 | 0 | — |
| `hostInfo` | partial | 0 | 0 | 3 | 2 | 0 | 1 | — |
| `listCommands` | partial | 0 | 0 | 1 | 1 | 0 | 1 | — |
| `lockInfo` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `ping` | partial | 0 | 0 | 9 | 6 | 3 | 0 | — |
| `profile` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `serverStatus` | partial | 0 | 9 | 0 | 9 | 0 | 0 | — |
| `shardConnPoolStats` | removed in 5.0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `top` | partial | 0 | 0 | 7 | 7 | 0 | 0 | — |
| `validate` | partial | 0 | 0 | 1 | 1 | 0 | 0 | 1/5 |
| `validateDBMetadata` | partial | 0 | 0 | 11 | 11 | 0 | 2 | 3/3 |
| `whatsmyuri` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |

### Outside the command index

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `getLastError` | removed in 5.1 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getMore` | partial | 0 | 122 | 40 | 152 | 10 | 114 | 4/4 |

### Query Plan Cache Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `planCacheClear` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/5 |
| `planCacheClearFilters` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/5 |
| `planCacheListFilters` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `planCacheSetFilter` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/6 |

### Query and Write Operation Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `bulkWrite` | partial | 0 | 1 | 18 | 19 | 0 | 24 | 20/21 |
| `delete` | partial | 0 | 21 | 65 | 84 | 0 | 33 | 10/10 |
| `find` | partial | 3 | 121 | 524 | 635 | 13 | 151 | 21/22 |
| `findAndModify` | partial | 0 | 9 | 19 | 25 | 3 | 9 | 15/15 |
| `insert` | partial | 1 | 115 | 278 | 386 | 4 | 125 | 6/6 |
| `update` | partial | 0 | 30 | 146 | 173 | 1 | 52 | 16/16 |

### Replication Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `appendOplogNote` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `applyOps` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `hello` | partial | 0 | 1 | 2 | 3 | 0 | 0 | — |
| `replSetAbortPrimaryCatchUp` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `replSetFreeze` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `replSetGetConfig` | partial | 0 | 1 | 0 | 1 | 0 | 0 | 0/2 |
| `replSetGetStatus` | partial | 0 | 1 | 0 | 1 | 0 | 0 | — |
| `replSetInitiate` | partial | 0 | 1 | 0 | 1 | 0 | 0 | — |
| `replSetMaintenance` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `replSetReconfig` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `replSetResizeOplog` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `replSetStepDown` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `replSetSyncFrom` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |

### Role Management Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `createRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/5 |
| `dropAllRolesFromDatabase` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `dropRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `grantPrivilegesToRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `grantRolesToRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `invalidateUserCache` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `revokePrivilegesFromRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `revokeRolesFromRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `rolesInfo` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `updateRole` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/5 |

### Session Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `abortTransaction` | partial | 0 | 3 | 0 | 3 | 0 | 1 | — |
| `commitTransaction` | partial | 0 | 19 | 0 | 17 | 2 | 7 | — |
| `endSessions` | partial | 0 | 32 | 0 | 32 | 0 | 0 | — |
| `killAllSessions` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `killAllSessionsByPattern` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `killSessions` | partial | 0 | 2 | 0 | 2 | 0 | 0 | — |
| `refreshSessions` | partial | 0 | 2 | 0 | 2 | 0 | 0 | — |
| `startSession` | partial | 0 | 41 | 0 | 41 | 0 | 0 | — |

### Sharding Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `abortMoveCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `abortReshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `abortUnshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `addShard` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `addShardToZone` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `analyzeShardKey` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `balancerCollectionStatus` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `balancerStart` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `balancerStatus` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `balancerStop` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `checkMetadataConsistency` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `cleanupOrphaned` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `cleanupReshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `clearJumboFlag` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `commitReshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `configureCollectionBalancing` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/4 |
| `configureQueryAnalyzer` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `enableSharding` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `flushRouterConfig` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `getShardMap` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `isdbgrid` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `listShards` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `mergeAllChunksOnShard` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `mergeChunks` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `moveChunk` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/7 |
| `moveCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `movePrimary` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `moveRange` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/6 |
| `refineCollectionShardKey` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `removeShard` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `removeShardFromZone` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `reshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/7 |
| `setAllowMigrations` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `shardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/8 |
| `shardingState` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `split` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `transitionFromDedicatedConfigServer` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `transitionToDedicatedConfigServer` | open | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `unsetSharding` | removed in 5.0 | 0 | 0 | 0 | 0 | 0 | 0 | — |
| `unshardCollection` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/1 |
| `updateZoneKeyRange` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |

### User Management Commands

| Command | Status | configured | replica | standalone | OK | Error | C events | Options |
|---|---|---|---|---|---|---|---|---|
| `createUser` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/9 |
| `dropAllUsersFromDatabase` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `dropUser` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/2 |
| `grantRolesToUser` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `revokeRolesFromUser` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/3 |
| `updateUser` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/8 |
| `usersInfo` | open | 0 | 0 | 0 | 0 | 0 | 0 | 0/6 |

## Operator pages

A citation can support a related rule. It does not establish complete operator semantics.

| Family | Cited | Without a citation |
|---|---|---|
| aggregation | 40 | 168 |
| projection | 0 | 3 |
| query | 20 | 18 |
| update | 21 | 1 |

## C driver entry points

Each explicitly modeled call counts once, even if the driver rejects it locally or sends multiple commands. Internal calls by the adapter do not count. Use `coverage --details` for each declaration, its source location and counts by profile.

| Header | With a call | Without a call |
|---|---|---|
| `mongoc-apm.h` | 0 | 79 |
| `mongoc-bulk-operation.h` | 0 | 31 |
| `mongoc-bulkwrite.h` | 1 | 67 |
| `mongoc-change-stream.h` | 4 | 0 |
| `mongoc-client-pool.h` | 0 | 16 |
| `mongoc-client-session.h` | 12 | 29 |
| `mongoc-client-side-encryption.h` | 0 | 114 |
| `mongoc-client.h` | 8 | 37 |
| `mongoc-collection.h` | 19 | 24 |
| `mongoc-cursor.h` | 12 | 8 |
| `mongoc-database.h` | 5 | 21 |
| `mongoc-error.h` | 0 | 1 |
| `mongoc-gridfs-bucket.h` | 0 | 12 |
| `mongoc-gridfs-file-list.h` | 0 | 3 |
| `mongoc-gridfs-file.h` | 0 | 13 |
| `mongoc-gridfs.h` | 0 | 10 |
| `mongoc-handshake.h` | 0 | 1 |
| `mongoc-init.h` | 0 | 2 |
| `mongoc-log.h` | 0 | 6 |
| `mongoc-rand.h` | 0 | 3 |
| `mongoc-sleep.h` | 0 | 2 |
| `mongoc-socket.h` | 0 | 17 |
| `mongoc-ssl.h` | 0 | 1 |
| `mongoc-stream-buffered.h` | 0 | 1 |
| `mongoc-stream-file.h` | 0 | 3 |
| `mongoc-stream-gridfs.h` | 0 | 1 |
| `mongoc-stream-socket.h` | 0 | 2 |
| `mongoc-stream-tls.h` | 0 | 3 |
| `mongoc-stream.h` | 0 | 15 |
| `mongoc-structured-log.h` | 0 | 18 |
| `mongoc-uri.h` | 0 | 51 |
| `mongoc-version-functions.h` | 0 | 5 |
| `mongoc-write-concern.h` | 0 | 20 |
