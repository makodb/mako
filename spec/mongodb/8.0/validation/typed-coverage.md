# Manual command option evidence

Revision `b66d66a984801ebcaba0a0b4777ec003e839d7cf` covers 461 manual option cells,
460 distinct paths and 99 commands with option rows.
The reference audit has SHA-256 `804172a981d2fea6e3ea8abc61e08d9f07342c01badb339a730eda85ab01d8fd`.

Each fraction counts distinct paths with at least one matching witness
over paths with a scheduled witness. Every scheduled copy of that
witness must pass. An accepted request can ignore an option. A typed
field on an error can be unrelated to the error. An invalid type is a
deliberate type mismatch with a predicted rejection. A pair changes
only that path on one history and requires both a success and an error.
Type pairs change the type. Value pairs use two compatible values.
A path with both kinds counts once in the last column.

| Command | Paths | Accepted | Typed on error | Invalid type | Type pair | Value pair | Either pair |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **All** | 460 | 455/455 | 368/371 | 372/384 | 370/382 | 79/79 | 373/384 |
| `addShard` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `addShardToZone` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `aggregate` | 12 | 12/12 | 10/10 | 11/11 | 11/11 | 6/6 | 11/11 |
| `appendOplogNote` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `autoCompact` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `balancerStart` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `balancerStop` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `bulkWrite` | 21 | 21/21 | 11/11 | 20/20 | 20/20 | 0/0 | 20/20 |
| `checkMetadataConsistency` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 1/1 | 4/4 |
| `clearJumboFlag` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `cloneCollectionAsCapped` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `collStats` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `compact` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `compactStructuredEncryptionData` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `configureCollectionBalancing` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 0/0 | 4/4 |
| `configureQueryAnalyzer` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| `connectionStatus` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `convertToCapped` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `count` | 8 | 8/8 | 3/3 | 7/7 | 7/7 | 0/0 | 7/7 |
| `create` | 22 | 22/22 | 19/19 | 21/21 | 21/21 | 1/1 | 21/21 |
| `createIndexes` | 24 | 24/24 | 22/22 | 23/23 | 23/23 | 4/4 | 23/23 |
| `createRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 1/1 | 6/6 |
| `createSearchIndexes` | 12 | 12/12 | 12/12 | 4/4 | 4/4 | 0/0 | 4/4 |
| `createUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 0/0 | 9/9 |
| `currentOp` | 4 | 4/4 | 1/2 | 0/2 | 0/2 | 1/1 | 1/3 |
| `dataSize` | 4 | 4/4 | 4/4 | 4/4 | 4/4 | 0/0 | 4/4 |
| `dbHash` | 2 | 2/2 | 1/2 | 1/2 | 1/2 | 0/0 | 1/2 |
| `dbStats` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
| `delete` | 10 | 10/10 | 4/4 | 9/9 | 9/9 | 1/1 | 9/9 |
| `distinct` | 7 | 7/7 | 4/4 | 6/6 | 6/6 | 2/2 | 6/6 |
| `drop` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropAllRolesFromDatabase` | 2 | 2/2 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropAllUsersFromDatabase` | 2 | 2/2 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropConnections` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropDatabase` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropIndexes` | 3 | 3/3 | 1/1 | 2/2 | 2/2 | 1/1 | 2/2 |
| `dropRole` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `dropSearchIndex` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
| `dropUser` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `enableSharding` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `explain` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 | 1/1 |
| `find` | 22 | 22/22 | 16/16 | 21/21 | 21/21 | 6/6 | 21/21 |
| `findAndModify` | 15 | 15/15 | 9/9 | 14/14 | 14/14 | 3/3 | 14/14 |
| `fsync` | 3 | 3/3 | 2/3 | 0/2 | 0/2 | 0/0 | 0/2 |
| `getDefaultRWConcern` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `getMore` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 0/0 | 3/3 |
| `getParameter` | 2 | 2/2 | 1/1 | 0/0 | 0/0 | 1/1 | 1/1 |
| `grantPrivilegesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 0/0 | 2/2 |
| `grantRolesToRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `grantRolesToUser` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 0/0 | 2/2 |
| `insert` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 1/1 | 5/5 |
| `killCursors` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 1/1 | 1/1 |
| `killOp` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `listCollections` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listDatabases` | 4 | 4/4 | 2/2 | 3/3 | 3/3 | 0/0 | 3/3 |
| `listIndexes` | 2 | 2/2 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `logRotate` | 1 | 1/1 | 0/0 | 0/1 | 0/1 | 0/0 | 0/1 |
| `mapReduce` | 15 | 15/15 | 15/15 | 14/14 | 14/14 | 5/5 | 14/14 |
| `mergeAllChunksOnShard` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 0/0 | 2/2 |
| `mergeChunks` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `moveChunk` | 7 | 7/7 | 7/7 | 7/7 | 7/7 | 2/2 | 7/7 |
| `moveCollection` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `moveRange` | 6 | 6/6 | 6/6 | 6/6 | 6/6 | 1/1 | 6/6 |
| `planCacheClear` | 5 | 5/5 | 5/5 | 4/4 | 4/4 | 1/1 | 4/4 |
| `planCacheClearFilters` | 5 | 5/5 | 5/5 | 4/4 | 4/4 | 1/1 | 4/4 |
| `planCacheListFilters` | 1 | 1/1 | 1/1 | 0/0 | 0/0 | 0/0 | 0/0 |
| `planCacheSetFilter` | 6 | 6/6 | 6/6 | 5/5 | 5/5 | 1/1 | 5/5 |
| `profile` | 3 | 3/3 | 1/1 | 3/3 | 3/3 | 1/1 | 3/3 |
| `refineCollectionShardKey` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `removeShardFromZone` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `renameCollection` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 1/1 | 3/3 |
| `replSetGetConfig` | 2 | 2/2 | 2/2 | 1/1 | 1/1 | 0/0 | 1/1 |
| `replSetReconfig` | 2 | 2/2 | 2/2 | 1/2 | 1/2 | 0/0 | 1/2 |
| `replSetResizeOplog` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 | 2/2 |
| `replSetStepDown` | 2 | 2/2 | 2/2 | 1/2 | 1/2 | 1/1 | 2/2 |
| `reshardCollection` | 7 | 7/7 | 7/7 | 7/7 | 7/7 | 0/0 | 7/7 |
| `revokePrivilegesFromRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 0/0 | 2/2 |
| `revokeRolesFromRole` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `revokeRolesFromUser` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `rolesInfo` | 4 | 4/4 | 1/1 | 3/3 | 3/3 | 0/0 | 3/3 |
| `rotateCertificates` | 1 | 1/1 | 0/0 | 1/1 | 1/1 | 0/0 | 1/1 |
| `setAllowMigrations` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 0/0 | 1/1 |
| `setAuditConfig` | 2 | 0/0 | 2/2 | 0/0 | 0/0 | 0/0 | 0/0 |
| `setDefaultRWConcern` | 4 | 4/4 | 4/4 | 3/3 | 3/3 | 2/2 | 3/3 |
| `setIndexCommitQuorum` | 3 | 3/3 | 3/3 | 2/2 | 2/2 | 1/1 | 2/2 |
| `setQuerySettings` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 2/2 | 6/6 |
| `setUserWriteBlockMode` | 2 | 2/2 | 2/2 | 2/2 | 2/2 | 1/1 | 2/2 |
| `shardCollection` | 8 | 8/8 | 8/8 | 8/8 | 8/8 | 1/1 | 8/8 |
| `shutdown` | 3 | 0/0 | 3/3 | 2/2 | 0/0 | 0/0 | 0/0 |
| `split` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 0/0 | 3/3 |
| `unshardCollection` | 1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 | 1/1 |
| `update` | 16 | 16/16 | 6/6 | 15/15 | 15/15 | 2/2 | 15/15 |
| `updateRole` | 7 | 7/7 | 7/7 | 6/6 | 6/6 | 0/0 | 6/6 |
| `updateSearchIndex` | 11 | 11/11 | 11/11 | 3/3 | 3/3 | 0/0 | 3/3 |
| `updateUser` | 10 | 10/10 | 10/10 | 9/9 | 9/9 | 2/2 | 9/9 |
| `updateZoneKeyRange` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 | 3/3 |
| `usersInfo` | 6 | 6/6 | 3/3 | 5/5 | 5/5 | 0/0 | 5/5 |
| `validate` | 5 | 5/5 | 5/5 | 1/5 | 1/5 | 0/0 | 1/5 |
| `validateDBMetadata` | 3 | 3/3 | 3/3 | 3/3 | 3/3 | 0/0 | 3/3 |

## Clean process exits

A clean shutdown requires a closed stream and exit status zero.
The ordinary acceptance and pair columns exclude these controls.

* [`shutdown.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L92) with 3/3 clean exits and 0/0 type pairs.
* [`shutdown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L67) with 3/3 clean exits and 1/1 type pairs.
* [`shutdown.timeoutSecs`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L80) with 3/3 clean exits and 1/1 type pairs.

## Search definition forwarding

Of 16 paths with a mistyped field in the service request,
16 matched the forwarding and error propagation checks.
Both that check and its control passed on 16 of
16 paths. The scripted service supplies the error.
The local rejection and pair columns above exclude those service errors.
Hosted validation remains untested.

* [`createSearchIndexes.indexes[].definition.analyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L34) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.analyzers`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L82) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L56) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings.dynamic`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L61) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.mappings.fields`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L74) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.searchAnalyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L43) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.storedSource`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L87) with 1/1 passing pairs.
* [`createSearchIndexes.indexes[].definition.synonyms`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L107) with 1/1 passing pairs.
* [`updateSearchIndex.definition.analyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L34) with 2/2 passing pairs.
* [`updateSearchIndex.definition.analyzers`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L82) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L56) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings.dynamic`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L61) with 2/2 passing pairs.
* [`updateSearchIndex.definition.mappings.fields`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L74) with 2/2 passing pairs.
* [`updateSearchIndex.definition.searchAnalyzer`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L43) with 2/2 passing pairs.
* [`updateSearchIndex.definition.storedSource`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L87) with 2/2 passing pairs.
* [`updateSearchIndex.definition.synonyms`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/includes/atlas-search-commands/search-index-definition-fields.rst#L107) with 2/2 passing pairs.

## Paths without a matched positive request

This count excludes clean process exits. A path tested only on an
error also receives no positive credit.

* [`setAuditConfig.auditAuthorizationSuccess`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setAuditConfig.txt#L80)
* [`setAuditConfig.filter`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/setAuditConfig.txt#L76)
* [`shutdown.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L92)
* [`shutdown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L67)
* [`shutdown.timeoutSecs`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/shutdown.txt#L80)

## Uncredited rejections and pairs

Each line identifies the failed steps in one planned witness. A missed
control can affect several pairs. Other successful attempts remain in
the table. The JSON lookup also lists uncredited ordinary requests.

* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_zone` at 3 with control 2. Failed positions 3.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_zero` at 3 with control 2. Failed positions 3.
* [`aggregate.pipeline`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/aggregate.txt#L94) valuePair in `all/standalone/constraint_expression_dateFromString_digits_year` at 3 with control 2. Failed positions 3.
* [`currentOp.$all`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L83) invalidType in `all/standalone/locks_option_all` at 2. Failed positions 2.
* [`currentOp.$all`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L83) typePair in `all/standalone/locks_option_all` at 2 with control 1. Failed positions 2.
* [`currentOp.$ownOps`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L74) invalidType in `all/standalone/locks_option_ownOps` at 2. Failed positions 2.
* [`currentOp.$ownOps`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/currentOp.txt#L74) typePair in `all/standalone/locks_option_ownOps` at 2 with control 1. Failed positions 2.
* [`dbHash.collections`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dbHash.txt#L74) invalidType in `all/standalone/diagnostic_type_dbHash_collections` at 6. Failed positions 6.
* [`dbHash.collections`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/dbHash.txt#L74) typePair in `all/standalone/diagnostic_type_dbHash_collections` at 6 with control 7. Failed positions 6.
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) invalidType in `all/standalone/write_type_delete_deletes_limit` at 2. Failed positions 2.
* [`delete.deletes[].limit`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/delete.txt#L174) typePair in `all/standalone/write_type_delete_deletes_limit` at 2 with control 4. Failed positions 2, 4.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) invalidType in `all/standalone/locks_option_fsyncLockAcquisitionTimeoutMillis` at 6. Failed positions 6.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) invalidType in `all/standalone/locks_type_field_int` at 2. Failed positions 2.
* [`fsync.fsyncLockAcquisitionTimeoutMillis`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L89) typePair in `all/standalone/locks_option_fsyncLockAcquisitionTimeoutMillis` at 6 with control 2. Failed positions 6.
* [`fsync.lock`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L99) invalidType in `all/standalone/locks_option_lock` at 6. Failed positions 6.
* [`fsync.lock`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/fsync.txt#L99) typePair in `all/standalone/locks_option_lock` at 6 with control 2. Failed positions 6.
* [`logRotate.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logRotate.txt#L72) invalidType in `all/log-reopen/rotation_type_log` at 7. Failed positions 7.
* [`logRotate.comment`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/logRotate.txt#L72) typePair in `all/log-reopen/rotation_type_log` at 7 with control 4. Failed positions 7.
* [`replSetReconfig.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetReconfig.txt#L66) invalidType in `all/replica/admin_type_config_force` at 3. Failed positions 3.
* [`replSetReconfig.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetReconfig.txt#L66) typePair in `all/replica/admin_type_config_force` at 3 with control 5. Failed positions 3, 5.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) invalidType in `all/replica/operation_type_stepdown_force` at 4. Failed positions 4.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) typePair in `all/replica/operation_type_stepdown_force` at 4 with control 6. Failed positions 4, 6.
* [`replSetStepDown.force`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/replSetStepDown.txt#L88) valuePair in `all/replica/operation_type_stepdown_force` at 2 with control 6. Failed positions 6.
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) invalidType in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4. Failed positions 4.
* [`validate.checkBSONConformance`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L128) typePair in `all/standalone/diagnostic_type_validate_checkBSONConformance` at 4 with control 5. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) invalidType in `all/standalone/diagnostic_type_validate_full` at 4. Failed positions 4.
* [`validate.full`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L95) typePair in `all/standalone/diagnostic_type_validate_full` at 4 with control 5. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) invalidType in `all/standalone/diagnostic_type_validate_metadata` at 4. Failed positions 4.
* [`validate.metadata`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L122) typePair in `all/standalone/diagnostic_type_validate_metadata` at 4 with control 5. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) invalidType in `all/standalone/diagnostic_type_validate_repair` at 4. Failed positions 4.
* [`validate.repair`](https://github.com/mongodb/docs/blob/050e16bf13c19f42689e75e92d4da213cfc04429/content/manual/v8.0/source/reference/command/validate.txt#L116) typePair in `all/standalone/diagnostic_type_validate_repair` at 4 with control 5. Failed positions 4.
