# Driver review and validation evidence

Revision `b1e42006ed6b76d6b2b3dcf550fc2d30a58563be`

Reconciled report SHA-256 `1431dfb41610e9c2669143dfeac92a843bd8f4d1514f0690762aeb88236e4d2b`

The review groups 3,857 flagged lines from 92 documents into 1,038 entries. The review records scope. Validation records what happened to the rules named by each entry. One rule can appear in many entries and test other behavior too. A failure elsewhere can affect this table. A passing link cannot close an open or partial entry.

The 1,303 distinct linked rules include 1,158 that passed at every site, 45 that passed at some sites and 100 with no passing site. This includes separate predictions for conflicting sources.

## Evidence by review status

All means every named rule passed at every scheduled site. Some means at least one site passed and at least one did not. None means no site passed for any named rule. Unlinked means the entry names no rule. The unit in this table is a review entry.

| Review status | All | Some | None | Unlinked | Total |
|---|---:|---:|---:|---:|---:|
| case | 312 | 43 | 2 | 0 | 357 |
| partial | 310 | 81 | 3 | 0 | 394 |
| dispute | 0 | 35 | 0 | 0 | 35 |
| open | 1 | 0 | 0 | 34 | 35 |
| other version | 0 | 0 | 0 | 14 | 14 |
| design | 18 | 4 | 0 | 107 | 129 |
| context | 0 | 1 | 0 | 73 | 74 |
| Total | 641 | 164 | 5 | 228 | 1,038 |

## Cases with no passing site for any linked rule

- [client-side-operations-timeout/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-side-operations-timeouttestsreadmemd) from line 476 (`client.fault_timeout_handshake_selection`, `client.timeout_no_server`)
- [enumerate-collections/enumerate-collections.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#enumerate-collectionsenumerate-collectionsmd) from line 167 (`client.list_collections_pages`)

## Review queue by source

Only entries marked case are split by validation outcome below. Follow each source link for its reviewed lines, scope and rules at this revision. The remaining columns cover open work, partial coverage and disputed interpretations. Design, context and other versions are included only in the preceding totals.

| Source | Open | Partial | Disputed | Cases, all | Cases, some | Cases, none |
|---|---:|---:|---:|---:|---:|---:|
| [auth/auth.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#authauthmd) | 9 | 19 | 0 | 4 | 0 | 0 |
| [client-side-encryption/client-side-encryption.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-side-encryptionclient-side-encryptionmd) | 5 | 16 | 0 | 2 | 0 | 0 |
| [ocsp-support/ocsp-support.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#ocsp-supportocsp-supportmd) | 3 | 6 | 0 | 4 | 0 | 0 |
| [unified-test-format/unified-test-format.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#unified-test-formatunified-test-formatmd) | 2 | 50 | 0 | 6 | 0 | 0 |
| [server-discovery-and-monitoring/server-monitoring.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringserver-monitoringmd) | 2 | 11 | 0 | 2 | 0 | 0 |
| [crud/bulk-write.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#crudbulk-writemd) | 2 | 4 | 2 | 6 | 7 | 0 |
| [client-side-encryption/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-side-encryptiontestsreadmemd) | 2 | 3 | 0 | 1 | 0 | 0 |
| [server-selection/server-selection.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-selectionserver-selectionmd) | 1 | 14 | 3 | 9 | 1 | 0 |
| [load-balancers/load-balancers.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#load-balancersload-balancersmd) | 1 | 11 | 0 | 6 | 1 | 0 |
| [sessions/driver-sessions.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#sessionsdriver-sessionsmd) | 1 | 9 | 4 | 10 | 0 | 0 |
| [retryable-writes/retryable-writes.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#retryable-writesretryable-writesmd) | 1 | 8 | 1 | 9 | 0 | 0 |
| [message/OP_MSG.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#messageop_msgmd) | 1 | 3 | 1 | 4 | 2 | 0 |
| [client-backpressure/client-backpressure.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-backpressureclient-backpressuremd) | 1 | 3 | 0 | 5 | 0 | 0 |
| [server-discovery-and-monitoring/server-discovery-and-monitoring-tests.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringserver-discovery-and-monitoring-testsmd) | 1 | 2 | 0 | 0 | 0 | 0 |
| [atlas-sfp-testing/atlas-sfp-testing.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#atlas-sfp-testingatlas-sfp-testingmd) | 1 | 0 | 0 | 0 | 0 | 0 |
| [auth/tests/mongodb-aws.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#authtestsmongodb-awsmd) | 1 | 0 | 0 | 0 | 0 | 0 |
| [serverless-testing/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#serverless-testingreadmemd) | 1 | 0 | 0 | 0 | 0 | 0 |
| [connection-monitoring-and-pooling/connection-monitoring-and-pooling.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connection-monitoring-and-poolingconnection-monitoring-and-poolingmd) | 0 | 22 | 0 | 3 | 1 | 0 |
| [server-discovery-and-monitoring/server-discovery-and-monitoring.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringserver-discovery-and-monitoringmd) | 0 | 18 | 0 | 7 | 2 | 0 |
| [client-side-operations-timeout/client-side-operations-timeout.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-side-operations-timeoutclient-side-operations-timeoutmd) | 0 | 16 | 0 | 5 | 2 | 0 |
| [gridfs/gridfs-spec.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#gridfsgridfs-specmd) | 0 | 13 | 4 | 12 | 0 | 0 |
| [mongodb-handshake/handshake.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#mongodb-handshakehandshakemd) | 0 | 13 | 1 | 2 | 1 | 0 |
| [initial-dns-seedlist-discovery/initial-dns-seedlist-discovery.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#initial-dns-seedlist-discoveryinitial-dns-seedlist-discoverymd) | 0 | 10 | 0 | 11 | 0 | 0 |
| [transactions/transactions.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#transactionstransactionsmd) | 0 | 9 | 6 | 14 | 1 | 0 |
| [open-telemetry/open-telemetry.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#open-telemetryopen-telemetrymd) | 0 | 9 | 0 | 0 | 2 | 0 |
| [server-discovery-and-monitoring/server-discovery-and-monitoring-logging-and-monitoring.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringserver-discovery-and-monitoring-logging-and-monitoringmd) | 0 | 9 | 0 | 0 | 1 | 0 |
| [connection-string/connection-string-spec.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connection-stringconnection-string-specmd) | 0 | 8 | 0 | 7 | 1 | 0 |
| [polling-srv-records-for-mongos-discovery/polling-srv-records-for-mongos-discovery.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#polling-srv-records-for-mongos-discoverypolling-srv-records-for-mongos-discoverymd) | 0 | 8 | 0 | 2 | 0 | 0 |
| [retryable-reads/retryable-reads.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#retryable-readsretryable-readsmd) | 0 | 7 | 1 | 7 | 0 | 0 |
| [change-streams/change-streams.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#change-streamschange-streamsmd) | 0 | 7 | 0 | 12 | 0 | 0 |
| [crud/crud.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#crudcrudmd) | 0 | 6 | 3 | 11 | 1 | 0 |
| [client-side-operations-timeout/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-side-operations-timeouttestsreadmemd) | 0 | 5 | 0 | 1 | 2 | 1 |
| [logging/logging.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#loggingloggingmd) | 0 | 5 | 0 | 3 | 0 | 0 |
| [extended-json/extended-json.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#extended-jsonextended-jsonmd) | 0 | 4 | 0 | 6 | 2 | 0 |
| [index-management/index-management.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#index-managementindex-managementmd) | 0 | 3 | 1 | 6 | 0 | 0 |
| [read-write-concern/read-write-concern.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#read-write-concernread-write-concernmd) | 0 | 3 | 0 | 5 | 1 | 0 |
| [bson-decimal128/decimal128.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-decimal128decimal128md) | 0 | 3 | 0 | 2 | 0 | 0 |
| [causal-consistency/causal-consistency.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#causal-consistencycausal-consistencymd) | 0 | 3 | 0 | 4 | 0 | 0 |
| [command-logging-and-monitoring/command-logging-and-monitoring.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#command-logging-and-monitoringcommand-logging-and-monitoringmd) | 0 | 3 | 0 | 8 | 0 | 0 |
| [run-command/run-command.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#run-commandrun-commandmd) | 0 | 3 | 0 | 14 | 0 | 0 |
| [server-discovery-and-monitoring/server-discovery-and-monitoring-summary.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringserver-discovery-and-monitoring-summarymd) | 0 | 3 | 0 | 4 | 0 | 0 |
| [socks5-support/socks5.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#socks5-supportsocks5md) | 0 | 3 | 0 | 1 | 0 | 0 |
| [transactions-convenient-api/transactions-convenient-api.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#transactions-convenient-apitransactions-convenient-apimd) | 0 | 3 | 0 | 3 | 0 | 0 |
| [uri-options/uri-options.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#uri-optionsuri-optionsmd) | 0 | 3 | 0 | 2 | 0 | 0 |
| [bson-objectid/objectid.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-objectidobjectidmd) | 0 | 2 | 0 | 0 | 2 | 0 |
| [versioned-api/versioned-api.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#versioned-apiversioned-apimd) | 0 | 2 | 0 | 3 | 2 | 0 |
| [auth/tests/mongodb-oidc.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#authtestsmongodb-oidcmd) | 0 | 2 | 0 | 0 | 0 | 0 |
| [dbref/dbref.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#dbrefdbrefmd) | 0 | 2 | 0 | 7 | 0 | 0 |
| [faas-automated-testing/faas-automated-testing.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#faas-automated-testingfaas-automated-testingmd) | 0 | 2 | 0 | 0 | 0 | 0 |
| [initial-dns-seedlist-discovery/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#initial-dns-seedlist-discoverytestsreadmemd) | 0 | 2 | 0 | 4 | 0 | 0 |
| [ocsp-support/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#ocsp-supporttestsreadmemd) | 0 | 2 | 0 | 0 | 0 | 0 |
| [enumerate-collections/enumerate-collections.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#enumerate-collectionsenumerate-collectionsmd) | 0 | 1 | 2 | 1 | 2 | 1 |
| [find_getmore_killcursors_commands/find_getmore_killcursors_commands.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#find_getmore_killcursors_commandsfind_getmore_killcursors_commandsmd) | 0 | 1 | 2 | 7 | 0 | 0 |
| [retryable-writes/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#retryable-writestestsreadmemd) | 0 | 1 | 1 | 1 | 1 | 0 |
| [mongodb-handshake/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#mongodb-handshaketestsreadmemd) | 0 | 1 | 1 | 3 | 0 | 0 |
| [sessions/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#sessionstestsreadmemd) | 0 | 1 | 1 | 3 | 0 | 0 |
| [bson-corpus/bson-corpus.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-corpusbson-corpusmd) | 0 | 1 | 0 | 7 | 3 | 0 |
| [connection-string/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connection-stringtestsreadmemd) | 0 | 1 | 0 | 2 | 1 | 0 |
| [server-selection/server-selection-tests.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-selectionserver-selection-testsmd) | 0 | 1 | 0 | 4 | 1 | 0 |
| [bson-binary-vector/bson-binary-vector.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-binary-vectorbson-binary-vectormd) | 0 | 1 | 0 | 2 | 0 | 0 |
| [change-streams/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#change-streamstestsreadmemd) | 0 | 1 | 0 | 2 | 0 | 0 |
| [command-logging-and-monitoring/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#command-logging-and-monitoringtestsreadmemd) | 0 | 1 | 0 | 1 | 0 | 0 |
| [compression/OP_COMPRESSED.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#compressionop_compressedmd) | 0 | 1 | 0 | 5 | 0 | 0 |
| [connection-monitoring-and-pooling/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connection-monitoring-and-poolingtestsreadmemd) | 0 | 1 | 0 | 1 | 0 | 0 |
| [connections-survive-step-down/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connections-survive-step-downtestsreadmemd) | 0 | 1 | 0 | 0 | 0 | 0 |
| [crud/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#crudtestsreadmemd) | 0 | 1 | 0 | 1 | 0 | 0 |
| [load-balancers/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#load-balancerstestsreadmemd) | 0 | 1 | 0 | 0 | 0 | 0 |
| [open-telemetry/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#open-telemetrytestsreadmemd) | 0 | 1 | 0 | 0 | 0 | 0 |
| [retryable-reads/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#retryable-readstestsreadmemd) | 0 | 1 | 0 | 4 | 0 | 0 |
| [server-discovery-and-monitoring/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-discovery-and-monitoringtestsreadmemd) | 0 | 1 | 0 | 2 | 0 | 0 |
| [sessions/snapshot-sessions.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#sessionssnapshot-sessionsmd) | 0 | 1 | 0 | 5 | 0 | 0 |
| [transactions/tests/legacy-test-format.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#transactionstestslegacy-test-formatmd) | 0 | 1 | 0 | 0 | 0 | 0 |
| [versioned-api/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#versioned-apitestsreadmemd) | 0 | 1 | 0 | 0 | 0 | 0 |
| [max-staleness/max-staleness-tests.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#max-stalenessmax-staleness-testsmd) | 0 | 0 | 1 | 2 | 0 | 0 |
| [connection-monitoring-and-pooling/tests/cmap-format/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#connection-monitoring-and-poolingtestscmap-formatreadmemd) | 0 | 0 | 0 | 0 | 2 | 0 |
| [enumerate-databases/enumerate-databases.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#enumerate-databasesenumerate-databasesmd) | 0 | 0 | 0 | 2 | 1 | 0 |
| [auth/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#authtestsreadmemd) | 0 | 0 | 0 | 1 | 0 | 0 |
| [bson-binary-uuid/uuid.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-binary-uuiduuidmd) | 0 | 0 | 0 | 2 | 0 | 0 |
| [bson-binary-vector/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#bson-binary-vectortestsreadmemd) | 0 | 0 | 0 | 1 | 0 | 0 |
| [client-backpressure/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#client-backpressuretestsreadmemd) | 0 | 0 | 0 | 2 | 0 | 0 |
| [collation/collation.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#collationcollationmd) | 0 | 0 | 0 | 4 | 0 | 0 |
| [gridfs/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#gridfstestsreadmemd) | 0 | 0 | 0 | 1 | 0 | 0 |
| [max-staleness/max-staleness.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#max-stalenessmax-stalenessmd) | 0 | 0 | 0 | 2 | 0 | 0 |
| [max-staleness/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#max-stalenesstestsreadmemd) | 0 | 0 | 0 | 1 | 0 | 0 |
| [polling-srv-records-for-mongos-discovery/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#polling-srv-records-for-mongos-discoverytestsreadmemd) | 0 | 0 | 0 | 3 | 0 | 0 |
| [public-suffix-list/public-suffix-list.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#public-suffix-listpublic-suffix-listmd) | 0 | 0 | 0 | 2 | 0 | 0 |
| [server-selection/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#server-selectiontestsreadmemd) | 0 | 0 | 0 | 2 | 0 | 0 |
| [socks5-support/tests/README.md](https://github.com/makodb/mako/blob/b1e42006ed6b76d6b2b3dcf550fc2d30a58563be/spec/mongodb/8.0/driver-review.md#socks5-supporttestsreadmemd) | 0 | 0 | 0 | 2 | 0 | 0 |
