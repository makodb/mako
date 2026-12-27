fn main() {
    srpc::logging::Log::set_level(srpc::logging::Log::WARN);
    std::process::exit(mako_runtime::admin::run());
}
