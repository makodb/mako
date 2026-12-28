#pragma once

#include <rocksdb/cloud/cloud_file_system.h>

namespace mako_cloud {
std::shared_ptr<rocksdb::FileSystem> JournalFileSystem(
    std::shared_ptr<rocksdb::CloudFileSystem> cloud);
rocksdb::Status ProbeJournal(rocksdb::CloudFileSystem& cloud);
}  // namespace mako_cloud
