// Journal placement on a private, single-writer Moto prefix. Only the local
// RocksDB MANIFEST decides which SST filenames exist. Remote object listings
// and the working store's epoch/manifest protocol play no role here.
#include "journal.h"

#include <aws/core/utils/HashingUtils.h>
#include <rocksdb/cloud/cloud_storage_provider.h>
#include <sys/random.h>
#include <unistd.h>

#include <cstdio>
#include <fstream>
#include <string_view>

#include "util/coding.h"
#include "util/crc32c.h"

namespace mako_cloud {
namespace {
using namespace rocksdb;
using Hash = Aws::Utils::HashingUtils;

std::string Base(const std::string& path) {
  return path.substr(path.rfind('/') + 1);
}

bool IsTable(const std::string& path) {
  const auto name = Base(path);
  return name.size() > 4 && name.ends_with(".sst") &&
         name.find_first_not_of("0123456789") == name.size() - 4;
}

std::string Hex(const char* data) {
  static constexpr char digits[] = "0123456789abcdef";
  std::string hex;
  for (int i = 0; i < 16; ++i) {
    const auto c = static_cast<unsigned char>(data[i]);
    hex.push_back(digits[c >> 4]);
    hex.push_back(digits[c & 15]);
  }
  return hex;
}

// A 52-byte reference is smaller than a valid block-based journal table.
// Include the local basename and remote scope in the CRC to detect swapped
// references. Derive the key from trusted components, never from a stored path.
constexpr char kMagic[] = "MS3REF01";
constexpr uint64_t kReferenceSize = 52;
struct Table {
  uint64_t size = 0;
  std::string key;
  std::string etag;
};

uint32_t Checksum(CloudFileSystem& cloud, const std::string& name,
                  const std::string& bytes) {
  const auto scope =
      cloud.GetDestBucketName() + "/" + cloud.GetDestObjectPath() + "/" + name;
  return crc32c::Extend(crc32c::Value(scope.data(), scope.size()), bytes.data(),
                        48);
}

IOStatus Decode(CloudFileSystem& cloud, const std::string& name,
                const std::string& bytes, Table* table) {
  if (bytes.size() != kReferenceSize || !bytes.starts_with(kMagic) ||
      DecodeFixed32(bytes.data() + 48) != Checksum(cloud, name, bytes)) {
    return IOStatus::Corruption("Invalid journal table reference", name);
  }
  table->size = DecodeFixed64(bytes.data() + 8);
  table->key =
      cloud.GetDestObjectPath() + "/" + name + "-" + Hex(bytes.data() + 16);
  table->etag = "\"" + Hex(bytes.data() + 32) + "\"";
  return IOStatus::OK();
}

IOStatus Verify(CloudFileSystem& cloud, const Table& table) {
  CloudObjectInformation info;
  auto s = cloud.GetStorageProvider()->GetCloudObjectMetadata(
      cloud.GetDestBucketName(), table.key, &info);
  if (s.IsNotFound())
    return IOStatus::Corruption("Missing journal SST", table.key);
  if (!s.ok()) return s;
  if (info.size != table.size || info.content_hash != table.etag) {
    return IOStatus::Corruption("Journal SST changed", table.key);
  }
  return IOStatus::OK();
}

IOStatus Upload(CloudFileSystem& cloud, const std::string& path,
                const std::string& name, uint64_t size, std::string* bytes,
                Table* table) {
  // A killed flush can leave an unreferenced object and RocksDB may reuse the
  // file number. Each attempt gets an independent key and If-None-Match: *.
  char nonce[16];
  if (getrandom(nonce, sizeof(nonce), 0) != sizeof(nonce)) {
    return IOStatus::IOError("Generating journal SST id");
  }
  // A plain single-part PUT on the simulator has a quoted MD5 ETag.
  // This is a content check, not a credential or a signature.
  Aws::FStream input(path.c_str(), std::ios::binary | std::ios::in);
  if (!input) return IOStatus::IOError("Opening journal SST", path);
  auto digest = Hash::CalculateMD5(input);
  if (input.bad() || digest.GetLength() != 16) {
    return IOStatus::IOError("Reading journal SST", path);
  }
  bytes->assign(kMagic);
  PutFixed64(bytes, size);
  bytes->append(nonce, sizeof(nonce));
  bytes->append(reinterpret_cast<const char*>(digest.GetUnderlyingData()), 16);
  PutFixed32(bytes, Checksum(cloud, name, *bytes));
  auto s = Decode(cloud, name, *bytes, table);
  if (!s.ok()) return s;
  s = cloud.GetStorageProvider()->PutCloudObject(
      path, cloud.GetDestBucketName(), table->key);
  if (!s.ok()) return s;
  return Verify(cloud, *table);
}

IOStatus Publish(CloudFileSystem& cloud, const std::string& path,
                 uint64_t synced_size) {
  const auto& local = cloud.GetBaseFileSystem();
  uint64_t size;
  auto s = local->GetFileSize(path, {}, &size, nullptr);
  if (!s.ok()) return s;
  // WritableFileWriter calls Close even after a failed append or sync. Never
  // upload an abandoned output. Empty compaction outputs get discarded.
  if (size != synced_size) {
    return IOStatus::IOError("Unsynced journal SST", path);
  }
  if (size == 0) return IOStatus::OK();
  Table table;
  std::string bytes;
  s = Upload(cloud, path, Base(path), size, &bytes, &table);
  if (!s.ok()) return s;

  // The original local SST stays intact until the new reference is durable.
  // The rename and directory sync finish before the engine can commit a
  // VersionEdit referring to this SST. Only unreferenced objects can leak.
  const auto slash = path.rfind('/');
  const auto dir = slash == std::string::npos ? "." : path.substr(0, slash + 1);
  const auto tmp = dir + "/.mako-ref-" + Hex(bytes.data() + 16);
  std::unique_ptr<FSWritableFile> ref;
  FileOptions opts;
  opts.allow_fallocate = false;
  s = local->NewWritableFile(tmp, opts, &ref, nullptr);
  if (!s.ok()) return s;
  s = ref->Append(bytes, {}, nullptr);
  if (s.ok()) s = ref->Fsync({}, nullptr);
  auto closed = ref->Close({}, nullptr);
  if (s.ok()) s = closed;
  if (s.ok()) s = local->RenameFile(tmp, path, {}, nullptr);
  if (!s.ok()) {
    local->DeleteFile(tmp, {}, nullptr).PermitUncheckedError();
    return s;
  }
  std::unique_ptr<FSDirectory> parent;
  s = local->NewDirectory(dir, {}, &parent, nullptr);
  if (!s.ok()) return s;
  return parent->Fsync({}, nullptr);
}

class Output final : public FSWritableFileOwnerWrapper {
 public:
  Output(std::unique_ptr<FSWritableFile> file, std::string path,
         std::shared_ptr<CloudFileSystem> cloud)
      : FSWritableFileOwnerWrapper(std::move(file)),
        path_(std::move(path)),
        cloud_(std::move(cloud)) {}

  bool IsSyncThreadSafe() const override { return false; }

  IOStatus Sync(const IOOptions& opts, IODebugContext* dbg) override {
    return RecordSync(target()->Sync(opts, dbg), opts, dbg);
  }

  IOStatus Fsync(const IOOptions& opts, IODebugContext* dbg) override {
    return RecordSync(target()->Fsync(opts, dbg), opts, dbg);
  }

  IOStatus Close(const IOOptions& options, IODebugContext* dbg) override {
    if (!closed_) {
      closed_ = true;
      status_ = target()->Close(options, dbg);
      if (status_.ok()) status_ = Publish(*cloud_, path_, synced_size_);
    }
    return status_;
  }

 private:
  IOStatus RecordSync(IOStatus s, const IOOptions& opts, IODebugContext* dbg) {
    synced_size_ = s.ok() ? target()->GetFileSize(opts, dbg) : 0;
    return s;
  }

  std::string path_;
  std::shared_ptr<CloudFileSystem> cloud_;
  uint64_t synced_size_ = 0;
  bool closed_ = false;
  IOStatus status_;
};

// All non-table operations, including WAL syncs, manifest renames, local
// listings, locks and every deletion, are ordinary POSIX RocksDB operations.
class JournalFS final : public FileSystemWrapper {
 public:
  explicit JournalFS(std::shared_ptr<CloudFileSystem> cloud)
      : FileSystemWrapper(cloud->GetBaseFileSystem()),
        cloud_(std::move(cloud)) {}
  const char* Name() const override { return "MakoJournalS3Sim"; }
  void SupportedOps(int64_t& ops) override {
    ops = 0;
  }  // Synchronous GETs only.

  IOStatus NewWritableFile(const std::string& path, const FileOptions& opts,
                           std::unique_ptr<FSWritableFile>* out,
                           IODebugContext* dbg) override {
    auto s = target()->NewWritableFile(path, opts, out, dbg);
    if (s.ok() && IsTable(path)) {
      *out = std::make_unique<Output>(std::move(*out), path, cloud_);
    }
    return s;
  }

  IOStatus FileExists(const std::string& path, const IOOptions& opts,
                      IODebugContext* dbg) override {
    if (!IsTable(path)) return target()->FileExists(path, opts, dbg);
    uint64_t size;
    return GetFileSize(path, opts, &size, dbg);
  }

  IOStatus GetFileSize(const std::string& path, const IOOptions& opts,
                       uint64_t* size, IODebugContext* dbg) override {
    if (!IsTable(path)) return target()->GetFileSize(path, opts, size, dbg);
    Table table;
    auto s = Lookup(path, opts, dbg, &table);
    if (s.ok() && !table.key.empty()) s = Verify(*cloud_, table);
    if (s.ok()) *size = table.size;
    return s;
  }

  IOStatus GetChildrenFileAttributes(const std::string& dir,
                                     const IOOptions& opts,
                                     std::vector<FileAttributes>* result,
                                     IODebugContext* dbg) override {
    // Use the generic implementation so each local name sees our logical size.
    return FileSystem::GetChildrenFileAttributes(dir, opts, result, dbg);
  }

  IOStatus NewSequentialFile(const std::string& path, const FileOptions& opts,
                             std::unique_ptr<FSSequentialFile>* out,
                             IODebugContext* dbg) override {
    return Open(path, opts, out, dbg, &FileSystem::NewSequentialFile);
  }

  IOStatus NewRandomAccessFile(const std::string& path, const FileOptions& opts,
                               std::unique_ptr<FSRandomAccessFile>* out,
                               IODebugContext* dbg) override {
    return Open(path, opts, out, dbg, &FileSystem::NewRandomAccessFile);
  }

 private:
  IOStatus Lookup(const std::string& path, const IOOptions& opts,
                  IODebugContext* dbg, Table* table) {
    auto s = target()->GetFileSize(path, opts, &table->size, dbg);
    if (!s.ok() || table->size != kReferenceSize) return s;
    std::string bytes;
    s = ReadFileToString(target(), path, &bytes);
    if (!s.ok()) return s;
    return Decode(*cloud_, Base(path), bytes, table);
  }

  template <class File, class LocalOpen>
  IOStatus Open(const std::string& path, const FileOptions& opts,
                std::unique_ptr<File>* out, IODebugContext* dbg,
                LocalOpen local) {
    Table table;
    if (IsTable(path)) {
      auto s = Lookup(path, {}, dbg, &table);
      if (!s.ok()) return s;
    }
    if (table.key.empty()) return (target()->*local)(path, opts, out, dbg);
    std::unique_ptr<CloudStorageReadableFile> remote;
    auto s = cloud_->GetStorageProvider()->NewCloudReadableFile(
        cloud_->GetDestBucketName(), table.key, opts, &remote, dbg);
    if (s.IsNotFound())
      return IOStatus::Corruption("Missing journal SST", table.key);
    if (!s.ok()) return s;
    // The adapter's S3 reader snapshots the HEAD ETag and requires it in
    // every GET. Compare that very same snapshot to the local reference.
    char id[64];
    const auto length = remote->GetUniqueId(id, sizeof(id));
    if (std::string_view(id, length) != table.etag) {
      return IOStatus::Corruption("Journal SST ETag mismatch", table.key);
    }
    out->reset(remote.release());
    return IOStatus::OK();
  }

  std::shared_ptr<CloudFileSystem> cloud_;
};
}  // namespace

std::shared_ptr<rocksdb::FileSystem> JournalFileSystem(
    std::shared_ptr<rocksdb::CloudFileSystem> cloud) {
  return std::make_shared<JournalFS>(std::move(cloud));
}

rocksdb::Status ProbeJournal(rocksdb::CloudFileSystem& cloud) {
  using namespace rocksdb;
  // Probe an anonymous Linux file. No directory in the journal is touched.
  std::unique_ptr<FILE, decltype(&fclose)> file(std::tmpfile(), fclose);
  constexpr char data[] = "mako-journal-probe";
  constexpr size_t n = sizeof(data) - 1;
  if (!file || fwrite(data, 1, n, file.get()) != n || fflush(file.get()) != 0) {
    return Status::IOError("Writing journal probe");
  }
  Table table;
  std::string bytes;
  auto path = "/proc/self/fd/" + std::to_string(fileno(file.get()));
  auto s = Upload(cloud, path, "probe.sst", n, &bytes, &table);
  if (!s.ok()) return s;
  std::unique_ptr<CloudStorageReadableFile> input;
  s = cloud.GetStorageProvider()->NewCloudReadableFile(
      cloud.GetDestBucketName(), table.key, {}, &input, nullptr);
  if (!s.ok()) return s;
  Slice result;
  char scratch[n];
  s = static_cast<FSRandomAccessFile*>(input.get())
          ->Read(0, n, {}, &result, scratch, nullptr);
  if (!s.ok()) return s;
  if (result != Slice(data))
    return Status::Corruption("Journal probe mismatch");
  return Status::OK();
}
}  // namespace mako_cloud
