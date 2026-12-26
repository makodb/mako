#pragma once

#include <string>

#include "rocksdb/db.h"

namespace mako_cloud {

// Caller holds Mako's apply and schema gates. Writes a standalone native DB
// under a nonexistent path. The host still owns the STO-CHECKPOINT identity,
// snapshot reference, durability barrier, and authority to trim the journal.
rocksdb::Status PortableCheckpoint(rocksdb::DB* db, const std::string& dest);

}  // namespace mako_cloud
