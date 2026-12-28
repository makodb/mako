// Run through checkpoint_test.sh. No cloud credentials or network required.
#include "../checkpoint.h"

#include <sys/resource.h>

#include <csignal>
#include <cstdlib>
#include <filesystem>
#include <iostream>
#include <vector>

#include "rocksdb/file_system.h"
#include "rocksdb/metadata.h"
#include "rocksdb/utilities/stackable_db.h"

namespace {
namespace fs = std::filesystem;
using namespace rocksdb;

void Require(bool value, const std::string& message) {
  if (!value) {
    std::cerr << "checkpoint test failure: " << message << '\n';
    std::exit(1);
  }
}

void Check(const Status& status) { Require(status.ok(), status.ToString()); }

enum class Fault {
  None,
  ShortRead,
  CorruptSst,
  MissingManifest,
  Duplicate,
  Traversal,
  MissingCurrent,
  StaleManifest,
  FailedPin,
  FailedRelease,
  Compact
};

class FaultFile final : public FSRandomAccessFileOwnerWrapper {
 public:
  FaultFile(std::unique_ptr<FSRandomAccessFile> file, Fault fault)
      : FSRandomAccessFileOwnerWrapper(std::move(file)), fault_(fault) {}
  IOStatus Read(uint64_t offset, size_t n, const IOOptions& options,
                Slice* result, char* scratch,
                IODebugContext* dbg) const override {
    auto s = target()->Read(offset, n, options, result, scratch, dbg);
    if (s.ok() && !result->empty()) {
      if (fault_ == Fault::ShortRead) result->remove_suffix(1);
      if (fault_ == Fault::CorruptSst) {
        Require(result->data() == scratch, "expected buffered read");
        scratch[0] ^= 1;
      }
    }
    return s;
  }

 private:
  Fault fault_;
};

class FaultFS final : public FileSystemWrapper {
 public:
  FaultFS() : FileSystemWrapper(FileSystem::Default()) {}
  const char* Name() const override { return "FaultFS"; }
  IOStatus NewRandomAccessFile(const std::string& name, const FileOptions& opts,
                               std::unique_ptr<FSRandomAccessFile>* result,
                               IODebugContext* dbg) override {
    auto s = target()->NewRandomAccessFile(name, opts, result, dbg);
    if (s.ok() && name.ends_with(".sst")) {
      *result = std::make_unique<FaultFile>(std::move(*result), fault);
    }
    return s;
  }
  Fault fault = Fault::None;
};

class FaultDB final : public StackableDB {
 public:
  using StackableDB::StackableDB;
  FileSystem* GetFileSystem() const override { return &fs; }
  Status DisableFileDeletions() override {
    if (fs.fault == Fault::FailedPin) return Status::IOError("pin failed");
    auto s = db_->DisableFileDeletions();
    if (s.ok()) ++pins;
    return s;
  }
  Status EnableFileDeletions() override {
    --pins;
    auto s = db_->EnableFileDeletions();
    if (s.ok() && fs.fault == Fault::FailedRelease)
      return Status::IOError("release failed");
    return s;
  }
  Status GetLiveFilesStorageInfo(
      const LiveFilesStorageInfoOptions& opts,
      std::vector<LiveFileStorageInfo>* files) override {
    Require(opts.atomic_flush && opts.wal_size_for_flush == 0,
            "must flush all families");
    Require(pins == 1, "must pin before capture");
    auto s = db_->GetLiveFilesStorageInfo(opts, files);
    if (!s.ok()) return s;
    if (fs.fault == Fault::Duplicate) files->push_back(files->front());
    if (fs.fault == Fault::Traversal)
      files->front().relative_filename = "../escape";
    if (fs.fault == Fault::MissingManifest)
      std::erase_if(*files, [](const auto& file) {
        return file.file_type == kDescriptorFile;
      });
    if (fs.fault == Fault::MissingCurrent)
      std::erase_if(*files, [](const auto& file) {
        return file.file_type == kCurrentFile;
      });
    if (fs.fault == Fault::Compact) {
      // Install a new version between selecting the live set and reading
      // it. The pin protects old SSTs and manifest_length bounds the copy.
      return db_->CompactRange(CompactRangeOptions(), nullptr, nullptr);
    }
    return Status::OK();
  }
  Status GetLiveFiles(std::vector<std::string>& live, uint64_t* size,
                      bool flush) override {
    auto s = db_->GetLiveFiles(live, size, flush);
    if (fs.fault == Fault::StaleManifest) live.clear();
    return s;
  }
  int pins = 0;
  mutable FaultFS fs;
};

void Run(const fs::path& root) {
  Options opts;
  opts.create_if_missing = true;
  opts.create_missing_column_families = true;
  opts.use_fsync = true;
  opts.track_and_verify_wals_in_manifest = true;
  opts.wal_recovery_mode = WALRecoveryMode::kAbsoluteConsistency;
  ColumnFamilyOptions cf;
  cf.compression = kNoCompression;
  std::vector<ColumnFamilyDescriptor> families{
      {"default", cf}, {"__mako_internal_v2", cf}, {"users", cf}};
  std::vector<ColumnFamilyHandle*> handles;
  std::unique_ptr<DB> plain;
  Check(DB::Open(opts, (root / "source").string(), families, &handles, &plain));
  FaultDB db(std::move(plain));
  auto checkpoint = [&](const std::string& name) {
    auto s = mako_cloud::PortableCheckpoint(&db, (root / name).string());
    Require(db.pins == 0, "unbalanced deletion guard");
    return s;
  };
  Check(checkpoint("empty"));
  const std::string value(2 * 1024 * 1024 + 17, 'X');
  WriteBatch batch;
  batch.Put(handles[0], "key", "old");
  batch.Put(handles[1], "position", "100");
  batch.Put(handles[2], "big", value);
  WriteOptions sync;
  sync.sync = true;
  Check(db.Write(sync, &batch));
  Check(checkpoint("base"));
  Require(!checkpoint("base").ok(), "existing destination was replaced");
  for (Fault fault :
       {Fault::FailedPin, Fault::ShortRead, Fault::CorruptSst,
        Fault::MissingManifest, Fault::Duplicate, Fault::Traversal,
        Fault::MissingCurrent, Fault::StaleManifest, Fault::FailedRelease}) {
    db.fs.fault = fault;
    Require(!checkpoint("bad").ok(),
            "faulty checkpoint accepted " + std::to_string(int(fault)));
    Require(!fs::exists(root / "bad") && !fs::exists(root / "escape"),
            "bad output published");
  }
  db.fs.fault = Fault::None;

  // Bound output size in this dedicated test process to force a write error.
  struct rlimit original;
  Require(getrlimit(RLIMIT_FSIZE, &original) == 0, "getrlimit");
  auto limit = original;
  limit.rlim_cur = 1024 * 1024;
  std::signal(SIGXFSZ, SIG_IGN);
  Require(setrlimit(RLIMIT_FSIZE, &limit) == 0, "set file capacity");
  Status full = checkpoint("full");
  Require(setrlimit(RLIMIT_FSIZE, &original) == 0, "restore file capacity");
  Require(full.IsIOError() && !fs::exists(root / "full"),
          "failed output write");
  for (const auto& file : fs::directory_iterator(root)) {
    Require(!file.path().filename().string().starts_with(".mako-checkpoint-"),
            "staging leak");
  }

  batch.Clear();
  batch.Put(handles[0], "key", "new");
  batch.Put(handles[1], "position", "101");
  batch.Delete(handles[2], "big");
  Check(db.Write(sync, &batch));
  db.fs.fault = Fault::Compact;
  Check(checkpoint("suffix"));
  for (auto* h : handles) Check(db.DestroyColumnFamilyHandle(h));
  Check(db.Close());

  opts.create_if_missing = false;
  opts.create_missing_column_families = false;
  for (bool old : {true, false}) {
    handles.clear();
    std::unique_ptr<DB> copy;
    Check(DB::Open(opts, (root / (old ? "base" : "suffix")).string(), families,
                   &handles, &copy));
    std::string v;
    Check(copy->Get({}, handles[0], "key", &v));
    Require(v == (old ? "old" : "new"), "wrong committed row");
    Check(copy->Get({}, handles[1], "position", &v));
    Require(v == (old ? "100" : "101"), "wrong metadata");
    Status s = copy->Get({}, handles[2], "big", &v);
    Require(old ? s.ok() && v == value : s.IsNotFound(), "wrong user data");
    for (auto* h : handles) Check(copy->DestroyColumnFamilyHandle(h));
  }
  std::cout << "portable checkpoint and fault tests passed\n";
}
}  // namespace

int main(int argc, char** argv) {
  Require(argc == 2, "missing temporary directory");
  Run(argv[1]);
}
