#include <aws/core/Aws.h>
#include <aws/core/client/DefaultRetryStrategy.h>
#include <aws/s3/S3Client.h>
#include <rocksdb/c.h>
#include <rocksdb/cloud/cloud_file_system.h>
#include <rocksdb/db.h>
#include <rocksdb/version.h>

#include <cstdio>
#include <cstdlib>
#include <exception>
#include <memory>
#include <string>
#include <string_view>

#include "checkpoint.h"
#include "journal.h"

using rocksdb::DB;
using rocksdb::Env;
#include "pinned_wrappers.h"

static_assert(ROCKSDB_MAJOR == 11 && ROCKSDB_MINOR == 8 && ROCKSDB_PATCH == 1);
namespace {
using namespace rocksdb;

struct Sdk {
  Aws::SDKOptions options;
  Sdk() { Aws::InitAPI(options); }
  ~Sdk() { Aws::ShutdownAPI(options); }
};

// Keep these values in sync with checked() in src/lib.rs. The status code
// survives the FFI boundary independently of diagnostic text.
enum class CloudStatus : int { Ok = 0, Io = 1, Corruption = 2, Busy = 3 };

template <class F>
CloudStatus Checked(char* message, size_t capacity, F action) noexcept {
  try {
    Status s = action();
    if (s.ok()) return CloudStatus::Ok;
    snprintf(message, capacity, "%s", s.ToString().c_str());
    if (s.IsCorruption()) return CloudStatus::Corruption;
    if (s.IsBusy()) return CloudStatus::Busy;
  } catch (const std::exception& e) {
    snprintf(message, capacity, "%s", e.what());
  } catch (...) {
    snprintf(message, capacity, "unknown cloud exception");
  }
  return CloudStatus::Io;
}

Status Loopback(const char* bucket, const char* prefix, unsigned short port,
                std::shared_ptr<CloudFileSystem>* out, bool read_only = false) {
  const char* disabled = std::getenv("AWS_EC2_METADATA_DISABLED");
  if (!disabled || std::string_view(disabled) != "true") {
    return Status::InvalidArgument(
        "set AWS_EC2_METADATA_DISABLED=true for the loopback simulator");
  }
  static Sdk sdk;
  CloudFileSystemOptions cfg;
  cfg.credentials.InitializeSimple("simulation", "simulation");
  cfg.src_bucket.SetBucketPrefix("");
  cfg.src_bucket.SetBucketName(bucket);
  cfg.src_bucket.SetObjectPath(prefix);
  cfg.src_bucket.SetRegion("us-east-1");
  cfg.dest_bucket = cfg.src_bucket;
  cfg.keep_local_log_files = true;
  cfg.resync_on_open = true;
  cfg.roll_cloud_manifest_on_open = !read_only;
  cfg.local_sst_file_mode = LocalSstFileMode::kRemotePrimary;
  cfg.create_bucket_if_missing = false;
  cfg.run_purger = false;
  cfg.delete_cloud_invisible_files_on_open = false;
  cfg.s3_client_factory =
      [port](
          const std::shared_ptr<Aws::Auth::AWSCredentialsProvider>& credentials,
          const Aws::Client::ClientConfiguration& config) {
        auto client = config;
        client.scheme = Aws::Http::Scheme::HTTP;
        client.followRedirects = Aws::Client::FollowRedirectsPolicy::NEVER;
        client.allowSystemProxy = false;
        client.endpointOverride = ("127.0.0.1:" + std::to_string(port)).c_str();
        client.region = "us-east-1";
        client.connectTimeoutMs = 1000;
        client.requestTimeoutMs = 5000;
        client.retryStrategy =
            std::make_shared<Aws::Client::DefaultRetryStrategy>(0);
        return std::make_shared<Aws::S3::S3Client>(
            credentials, client,
            Aws::Client::AWSAuthV4Signer::PayloadSigningPolicy::Never, false);
      };
  CloudFileSystem* raw = nullptr;
  Status s = CloudFileSystemEnv::NewAwsFileSystem(FileSystem::Default(), cfg,
                                                  nullptr, &raw);
  if (!s.ok()) return s;
  out->reset(raw);
  return Status::OK();
}
}  // namespace

// Split the port's DBCloud::Open around ordinary, binding-owned DB::open_cf.
// The Rust owner holds the environment until the DB and all its handles close.
extern "C" CloudStatus mako_s3_prepare(const char* dir, const char* bucket,
                                const char* prefix, unsigned short port,
                                bool fresh, bool journal, bool read_only,
                                rocksdb_env_t** result, char* error,
                                size_t size) noexcept {
  return Checked(error, size, [&]() -> rocksdb::Status {
    using namespace rocksdb;
    std::shared_ptr<CloudFileSystem> fs;
    auto s = Loopback(bucket, prefix, port, &fs, read_only);
    if (!s.ok()) return s;
    if (journal) {
      auto local = mako_cloud::JournalFileSystem(std::move(fs));
      auto env = CloudFileSystemEnv::NewCompositeEnv(Env::Default(), local);
      *result = new rocksdb_env_t{env.release(), false};
      return Status::OK();
    }
    auto env = CloudFileSystemEnv::NewCompositeEnv(Env::Default(), fs);
    Options opts;
    opts.env = env.get();
    opts.create_if_missing = fresh;
    opts.use_fsync = true;
    s = fs->SanitizeLocalDirectory(opts, dir, read_only);
    if (!s.ok()) return s;
    if (fresh) {
      s = fs->CreateCloudManifest(
          dir, fs->GetCloudFileSystemOptions().new_cookie_on_open);
    } else {
      s = fs->LoadCloudManifest(dir, read_only);
    }
    if (!s.ok()) return s;
    *result = new rocksdb_env_t{env.release(), false};
    return Status::OK();
  });
}

extern "C" CloudStatus mako_s3_publish(rocksdb_t* handle, const char* dir, char* error,
                                size_t size) noexcept {
  return Checked(error, size, [&]() -> rocksdb::Status {
    auto fs = std::dynamic_pointer_cast<rocksdb::CloudFileSystem>(
        handle->rep->GetEnv()->GetFileSystem());
    if (!fs)
      return rocksdb::Status::InvalidArgument("expected cloud filesystem");
    return fs->UploadCloudManifest(
        dir, fs->GetCloudFileSystemOptions().new_cookie_on_open);
  });
}

extern "C" CloudStatus mako_s3_checkpoint(rocksdb_t* handle, const char* dest,
                                   const char* metadata, char* error,
                                   size_t size) noexcept {
  return Checked(error, size, [&]() {
    return mako_cloud::PortableCheckpoint(handle->rep, dest, metadata);
  });
}

extern "C" CloudStatus mako_s3_probe_journal(const char* bucket, const char* prefix,
                                      unsigned short port, char* error,
                                      size_t size) noexcept {
  return Checked(error, size, [&]() -> rocksdb::Status {
    std::shared_ptr<rocksdb::CloudFileSystem> fs;
    auto s = Loopback(bucket, prefix, port, &fs);
    if (!s.ok()) return s;
    return mako_cloud::ProbeJournal(*fs);
  });
}
