// Standalone C++ integration probe. All endpoints are loopback-only.
#include <aws/core/Aws.h>
#include <aws/core/client/DefaultRetryStrategy.h>
#include <aws/s3/S3Client.h>
#include <rocksdb/cloud/cloud_storage_provider.h>
#include <rocksdb/cloud/db_cloud.h>
#include <rocksdb/version.h>
#include <unistd.h>

#include <charconv>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <stdexcept>

#include "cloud/cloud_manifest.h"
#include "file/sequence_file_reader.h"
#include "file/writable_file_writer.h"
#include "util/coding.h"

namespace {
using namespace rocksdb;
constexpr auto bucket = "mako-probe";
static_assert(ROCKSDB_MAJOR == 11 && ROCKSDB_MINOR == 8 && ROCKSDB_PATCH == 1);

void check(bool ok, const std::string& message) {
  if (!ok) throw std::runtime_error(message);
}
void require(const Status& status) { check(status.ok(), status.ToString()); }

// Use the engine log writer so malformed records have valid checksums. A
// parser error must leave the caller without a usable filename mapping.
void manifest_records(const std::string& dir) {
  const auto fs = FileSystem::Default();
  const auto path = dir + "/CLOUDMANIFEST";
  auto parse = [&](std::initializer_list<std::string> records, bool valid) {
    {
      std::unique_ptr<WritableFileWriter> file;
      require(WritableFileWriter::Create(fs, path, {}, &file, nullptr));
      rocksdb::log::Writer writer(std::move(file), 0, false);
      for (const auto& record : records) {
        require(writer.AddRecord({}, record));
      }
      require(writer.file()->Sync({}, true));
    }
    std::unique_ptr<SequentialFileReader> reader;
    require(SequentialFileReader::Create(fs, path, {}, &reader, nullptr, nullptr));
    std::unique_ptr<CloudManifest> manifest;
    auto status = CloudManifest::LoadFromLog(std::move(reader), &manifest);
    if (valid) {
      require(status);
      check(manifest && manifest->GetCurrentEpoch() == "abcdef0123456789" &&
                manifest->GetEpoch(1) == "a",
            "incorrect valid epoch mapping");
    } else {
      check(status.IsCorruption() && !manifest, "accepted malformed CLOUDMANIFEST");
    }
  };
  auto epoch = [](bool current, const std::string& suffix) {
    std::string bytes;
    PutVarint32(&bytes, current ? 2 : 1);
    PutLengthPrefixedSlice(&bytes, suffix);
    if (!current) PutVarint64(&bytes, 5);
    return bytes;
  };
  const auto past = epoch(false, "a");
  const auto current = epoch(true, "abcdef0123456789");
  // Version and record count are single-byte varints for these fixtures.
  parse({"\1\2", past, current}, true);
  parse({}, false);
  parse({std::string("\1\0", 2)}, false);
  parse({"\1\1", past}, false);
  parse({"\1\2", current}, false);
  parse({"\1\2", current, past}, false);
  parse({"\1\2", current, current}, false);
  parse({"\1\1x", current}, false);
  parse({"\1\1", current + "x"}, false);
  for (const auto& bad : {"", "..", "a/../b", "A", "0123456789abcdef0"}) {
    parse({"\1\1", epoch(true, bad)}, false);
    parse({"\1\2", epoch(false, bad), current}, false);
  }
}

// Exercise error handling at the local filesystem boundary. Close the real
// file, then simulate a delayed error. A retry must not publish those bytes.
class FaultFile final : public FSWritableFileOwnerWrapper {
 public:
  using FSWritableFileOwnerWrapper::FSWritableFileOwnerWrapper;
  IOStatus Close(const IOOptions& opts, IODebugContext* dbg) override {
    auto st = target()->Close(opts, dbg);
    return st.ok() ? IOStatus::IOError("injected close failure") : st;
  }
};

class FaultFS final : public FileSystemWrapper {
 public:
  FaultFS() : FileSystemWrapper(FileSystem::Default()) {}
  const char* Name() const override { return "FaultFS"; }
  IOStatus NewWritableFile(const std::string& name, const FileOptions& opts,
                           std::unique_ptr<FSWritableFile>* file,
                           IODebugContext* dbg) override {
    auto st = target()->NewWritableFile(name, opts, file, dbg);
    if (st.ok() && name.ends_with(".sst-badclose")) {
      *file = std::make_unique<FaultFile>(std::move(*file));
    }
    return st;
  }
  IOStatus RenameFile(const std::string& src, const std::string& dest,
                      const IOOptions& opts, IODebugContext* dbg) override {
    if (dest.ends_with("MANIFEST-badrename")) {
      return IOStatus::IOError("injected rename failure");
    }
    return target()->RenameFile(src, dest, opts, dbg);
  }
};

void failures(const std::shared_ptr<CloudFileSystem>& fs,
              const std::string& dir) {
  const auto& store = fs->GetStorageProvider();
  const auto path = fs->GetDestObjectPath() + "/";
  auto file = [&](const std::string& name) {
    std::unique_ptr<CloudStorageWritableFile> f;
    require(store->NewCloudWritableFile(dir + "/" + name, bucket, path + name,
                                        {}, &f, nullptr));
    require(f->Append("new", {}, nullptr));
    return f;
  };

  for (const auto& name : {"000001.sst-badclose", "000002.sst-badput"}) {
    auto f = file(name);
    check(!f->Close({}, nullptr).ok(), "accepted SST close/upload failure");
    check(!f->Close({}, nullptr).ok(), "forgot SST error on repeated close");
    check(std::filesystem::exists(dir + "/" + name), "discarded failed SST");
  }

  std::ofstream(dir + "/MANIFEST-badrename") << "old";
  auto manifest = file("MANIFEST-badrename");
  check(!manifest->Fsync({}, nullptr).ok(), "accepted rename failure");
  check(!manifest->Sync({}, nullptr).ok(),
        "published stale bytes after failure");
  std::string old;
  std::ifstream(dir + "/MANIFEST-badrename") >> old;
  check(old == "old", "failed rename replaced existing metadata");
  check(!file("MANIFEST-badput")->Fsync({}, nullptr).ok(),
        "accepted MANIFEST upload failure");
  check(!file("MANIFEST-badput")->Sync({}, nullptr).ok(),
        "accepted MANIFEST upload failure with fdatasync");

  require(file("000003.sst-existing")->Close({}, nullptr));
  check(!file("000003.sst-existing")->Close({}, nullptr).ok(),
        "overwrote an immutable table");

  check(store->CreateBucket(bucket).IsNotSupported(),
        "allowed bucket creation");
  check(store->DeleteCloudObject(bucket, path + "a").IsNotSupported(),
        "allowed object deletion");
  check(store->EmptyBucket(bucket, path).IsNotSupported(), "allowed purge");
  for (const auto& key : {"outside", "nested/generation-2/file",
                          "nested/generation/../outside"}) {
    check(store->PutCloudObjectMetadata(bucket, key, {}).IsInvalidArgument(),
          "unscoped metadata write");
    check(store->PutCloudObject(dir + "/MANIFEST-badrename", bucket, key)
              .IsInvalidArgument(),
          "unscoped object write");
  }
  check(store->PutCloudObjectMetadata("another-bucket", path + "a", {})
            .IsInvalidArgument(),
        "cross-bucket write");

  FileLock *lock = nullptr, *second = nullptr;
  require(fs->LockFile(dir + "/LOCK", {}, &lock, nullptr));
  check(!fs->LockFile(dir + "/LOCK", {}, &second, nullptr).ok(),
        "acquired local lock twice");
  require(fs->UnlockFile(lock, {}, nullptr));
}

void probe(unsigned port, const std::string& prefix, const std::string& action,
           const std::string& dir, bool use_fsync) {
  check(GetRocksVersionAsString() == "11.8.1", "unexpected native RocksDB");
  CloudFileSystemOptions c;
  c.credentials.InitializeSimple("test", "test");
  c.src_bucket.SetBucketName(bucket);
  c.src_bucket.SetObjectPath(prefix);
  c.src_bucket.SetRegion("us-east-1");
  c.dest_bucket = c.src_bucket;
  c.s3_client_factory = [port](const auto& creds, const auto& input) {
    Aws::Client::ClientConfiguration cfg(input);
    cfg.scheme = Aws::Http::Scheme::HTTP;
    cfg.followRedirects = Aws::Client::FollowRedirectsPolicy::NEVER;
    cfg.allowSystemProxy = false;
    cfg.endpointOverride = ("127.0.0.1:" + std::to_string(port)).c_str();
    cfg.requestTimeoutMs = 4000;
    cfg.retryStrategy = std::make_shared<Aws::Client::DefaultRetryStrategy>(0);
    return std::make_shared<Aws::S3::S3Client>(
        creds, cfg, Aws::Client::AWSAuthV4Signer::PayloadSigningPolicy::Never,
        false);
  };
  CloudFileSystem* raw_fs = nullptr;
  auto status = CloudFileSystemEnv::NewAwsFileSystem(
      std::make_shared<FaultFS>(), c, nullptr, &raw_fs);
  std::shared_ptr<CloudFileSystem> fs(raw_fs);
  if (action == "invalid") {
    check(!status.ok() && !fs, "accepted invalid prefix");
    return;
  }
  require(status);
  if (action == "faults") {
    manifest_records(dir);
    failures(fs, dir);
    return;
  }

  auto env = CloudFileSystemEnv::NewCompositeEnv(Env::Default(), fs);
  Options options;
  options.env = env.get();
  options.create_if_missing = action == "write" || action == "crash";
  options.track_and_verify_wals_in_manifest = true;
  options.paranoid_checks = true;
  options.wal_recovery_mode = WALRecoveryMode::kAbsoluteConsistency;
  options.use_fsync = use_fsync;
  options.compression = kNoCompression;
  DBCloud* raw = nullptr;
  require(DBCloud::Open(options, dir, "", 0, &raw));
  std::unique_ptr<DBCloud> db(raw);
  const std::string data(128 * 1024, 'x');
  if (options.create_if_missing) {
    WriteOptions write;
    write.sync = true;
    WriteBatch batch;
    require(batch.Put("position", "100"));
    require(batch.Put("row", data));
    require(db->Write(write, &batch));
    require(db->Flush(FlushOptions()));
    if (action == "crash") {
      batch.Clear();
      require(batch.Put("position", "101"));
      require(batch.Put("row", "local WAL only"));
      require(db->Write(write, &batch));
      _exit(0);
    }
  }
  std::string value;
  require(db->Get({}, "position", &value));
  check(value == "100", "wrong remote recovery position");
  require(db->Get({}, "row", &value));
  check(value == data, "incorrect row value");
}
}  // namespace

int main(int argc, char** argv) {
  if (argc != 6) return 2;
  unsigned port = 0;
  auto end = argv[1] + std::strlen(argv[1]);
  auto parsed = std::from_chars(argv[1], end, port);
  if (parsed.ptr != end || parsed.ec != std::errc() || port == 0 ||
      port > 65535)
    return 2;
  Aws::SDKOptions sdk;
  Aws::InitAPI(sdk);
  int code = 0;
  try {
    probe(port, argv[2], argv[3], argv[4], std::string(argv[5]) == "fsync");
  } catch (const std::exception& error) {
    std::cerr << error.what() << '\n';
    code = 1;
  }
  Aws::ShutdownAPI(sdk);
  return code;
}
