#include "checkpoint.h"

#include <fcntl.h>

#include <algorithm>
#include <cerrno>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <memory>
#include <set>
#include <system_error>
#include <vector>

#include "rocksdb/env.h"
#include "rocksdb/file_system.h"
#include "rocksdb/metadata.h"

namespace mako_cloud {
namespace {

namespace fs = std::filesystem;
using rocksdb::DB;
using rocksdb::LiveFileStorageInfo;
using rocksdb::Status;

// Remote cleanup is disabled in the adapter. The engine pin also protects
// local files and obsolete SSTs while compaction changes the live version.
struct DeletionPin {
  DB* db;

  Status Release() {
    DB* pinned = db;
    db = nullptr;
    return pinned->EnableFileDeletions();
  }

  ~DeletionPin() {
    if (db) {
      Release().PermitUncheckedError();
    }
  }
};

struct Staging {
  fs::path directory;

  ~Staging() {
    if (!directory.empty()) {
      std::error_code ignored;
      fs::remove_all(directory, ignored);
    }
  }
};

Status SyncDirectory(const fs::path& path) {
  std::unique_ptr<rocksdb::Directory> dir;
  Status s = rocksdb::Env::Default()->NewDirectory(path.string(), &dir);
  return s.ok() ? dir->Fsync() : s;
}

Status CopyContents(rocksdb::FileSystem* source,
                    const LiveFileStorageInfo& info,
                    rocksdb::WritableFile* output, std::vector<char>& buffer) {
  if (!info.replacement_contents.empty()) {
    if (info.size != info.replacement_contents.size()) {
      return Status::Corruption("invalid replacement size",
                                info.relative_filename);
    }
    return output->Append(info.replacement_contents);
  }

  // Keep the logical filename on both sides. The source filesystem alone
  // resolves it through CLOUDMANIFEST into an epoch-specific object.
  const std::string path =
      (fs::path(info.directory) / info.relative_filename).string();
  uint64_t actual = 0;
  Status s = source->GetFileSize(path, {}, &actual, nullptr);
  if (!s.ok()) return s;
  if (actual < info.size || (!info.trim_to_size && actual != info.size)) {
    return Status::Corruption("checkpoint size mismatch", path);
  }
  std::unique_ptr<rocksdb::FSRandomAccessFile> input;
  s = source->NewRandomAccessFile(path, {}, &input, nullptr);
  if (!s.ok()) return s;
  uint64_t offset = 0;
  while (offset < info.size) {
    const size_t n = std::min<uint64_t>(info.size - offset, buffer.size());
    rocksdb::Slice bytes;
    s = input->Read(offset, n, {}, &bytes, buffer.data(), nullptr);
    if (!s.ok()) return s;
    if (bytes.size() != n) {
      return Status::Corruption("short checkpoint read", path);
    }
    s = output->Append(bytes);
    if (!s.ok()) return s;
    offset += n;
  }
  return Status::OK();
}

Status Capture(DB* db, const fs::path& dest) {
  rocksdb::LiveFilesStorageInfoOptions options;
  options.atomic_flush = true;
  options.wal_size_for_flush = 0;  // Force a flush across all families.
  std::vector<LiveFileStorageInfo> files;
  Status s = db->GetLiveFilesStorageInfo(options, &files);
  if (!s.ok()) return s;

  // All logical MANIFEST numbers in one cloud epoch map to the same local
  // pathname. Copy it first and reject a roll during capture. Once copied,
  // later compactions may freely append to or replace that file.
  auto descriptor = std::find_if(files.begin(), files.end(), [](const auto& f) {
    return f.file_type == rocksdb::kDescriptorFile;
  });
  if (descriptor == files.end()) return Status::Corruption("missing MANIFEST");
  std::iter_swap(files.begin(), descriptor);
  std::set<std::string> names;
  std::vector<char> buffer(1024 * 1024);
  rocksdb::EnvOptions local;
  local.allow_fallocate = false;
  for (const auto& file : files) {
    const auto& name = file.relative_filename;
    if (name.empty() || name == "." || name == ".." ||
        name.find('/') != std::string::npos ||
        name.find('\0') != std::string::npos || !names.insert(name).second) {
      return Status::Corruption("invalid checkpoint filename", name);
    }
    std::unique_ptr<rocksdb::WritableFile> output;
    s = rocksdb::Env::Default()->NewWritableFile((dest / name).string(),
                                                 &output, local);
    if (!s.ok()) return s;
    s = CopyContents(db->GetFileSystem(), file, output.get(), buffer);
    if (s.ok()) s = output->Fsync();
    s.UpdateIfOk(output->Close());
    if (!s.ok()) return s;
    if (file.file_type == rocksdb::kDescriptorFile) {
      std::vector<std::string> live;
      uint64_t manifest_length;
      s = db->GetLiveFiles(live, &manifest_length, false);
      if (!s.ok()) return s;
      if (manifest_length < file.size ||
          std::find(live.begin(), live.end(), "/" + name) == live.end()) {
        return Status::TryAgain("MANIFEST changed during checkpoint capture");
      }
    }
  }
  return SyncDirectory(dest);
}

Status Validate(DB* source, rocksdb::SequenceNumber expected,
                const std::string& dest, const std::string& metadata) {
  // No cloud handles, caches or Env from the source. An OK from
  // RocksDB's own Checkpoint is insufficient for remapped cloud files.
  rocksdb::DBOptions options;
  options.allow_fallocate = false;
  options.create_if_missing = false;
  options.paranoid_checks = true;
  options.track_and_verify_wals_in_manifest = true;
  options.wal_recovery_mode = rocksdb::WALRecoveryMode::kAbsoluteConsistency;
  options.file_checksum_gen_factory =
      source->GetDBOptions().file_checksum_gen_factory;

  std::vector<std::string> names;
  Status s = DB::ListColumnFamilies(options, dest, &names);
  if (!s.ok()) return s;
  std::vector<rocksdb::ColumnFamilyMetaData> source_families;
  source->GetRootDB()->GetAllColumnFamilyMetaData(&source_families);
  std::set<std::string> expected_names;
  for (const auto& cf : source_families) expected_names.insert(cf.name);
  if (expected_names != std::set<std::string>(names.begin(), names.end())) {
    return Status::Corruption("checkpoint column families differ from source");
  }
  std::vector<rocksdb::ColumnFamilyDescriptor> families;
  for (const auto& name : names) {
    rocksdb::ColumnFamilyOptions family;
    // The default family and every user family share the row comparator.
    // Borrow it for the lifetime of this check. Metadata remains bytewise.
    if (!metadata.empty() && name != metadata)
      family.comparator = source->DefaultColumnFamily()->GetComparator();
    families.emplace_back(name, family);
  }
  std::unique_ptr<DB> copy;
  std::vector<rocksdb::ColumnFamilyHandle*> handles;
  s = DB::OpenForReadOnly(options, dest, families, &handles, &copy);
  if (!s.ok()) return s;
  std::string original_id, copy_id;
  s = source->GetDbIdentity(original_id);
  if (s.ok()) s = copy->GetDbIdentity(copy_id);
  if (s.ok() &&
      (copy_id != original_id || copy->GetLatestSequenceNumber() != expected ||
       source->GetLatestSequenceNumber() != expected)) {
    s = Status::Corruption("checkpoint identity or sequence mismatch");
  }
  if (s.ok()) s = copy->VerifyChecksum();
  if (s.ok() && options.file_checksum_gen_factory)
    s = copy->VerifyFileChecksums({});
  for (auto* handle : handles)
    s.UpdateIfOk(copy->DestroyColumnFamilyHandle(handle));
  return s;
}

}  // namespace

Status PortableCheckpoint(DB* db, const std::string& dest,
                          const std::string& metadata) {
  const fs::path target(dest);
  if (!db || dest.find('\0') != std::string::npos ||
      target.filename().empty() || target.filename() == "." ||
      target.filename() == "..") {
    return Status::InvalidArgument("invalid checkpoint destination");
  }
  const fs::path parent = target.has_parent_path() ? target.parent_path() : ".";
  std::string tmp = (parent / ".mako-checkpoint-XXXXXX").string();
  if (!mkdtemp(tmp.data())) {
    return Status::IOError("create checkpoint staging directory",
                           std::generic_category().message(errno));
  }
  Staging stage{tmp};
  Status s = db->DisableFileDeletions();
  if (!s.ok()) return s;
  DeletionPin pin{db};
  const auto expected = db->GetLatestSequenceNumber();
  s = Capture(db, stage.directory);
  if (s.ok()) s = Validate(db, expected, tmp, metadata);
  s.UpdateIfOk(pin.Release());
  if (!s.ok()) return s;
  if (renameat2(AT_FDCWD, tmp.c_str(), AT_FDCWD, dest.c_str(),
                RENAME_NOREPLACE) != 0) {
    return Status::IOError("publish checkpoint directory",
                           std::generic_category().message(errno));
  }
  stage.directory.clear();
  return SyncDirectory(parent);
}

}  // namespace mako_cloud
