# Independent Rust engine/index tests. The engine-only profile omits native
# transactional rows entirely, including from the compiled source inventory.
set(_masstree_engine_default)
if(MAKO_BUILD_PROFILE STREQUAL "MASSTREE_ENGINE")
    set(_masstree_engine_default ALL)
endif()
add_custom_target(masstree_engine_build ${_masstree_engine_default}
    COMMAND "${CMAKE_COMMAND}" -E env ${MAKO_NATIVE_CARGO_ENV}
        "${Python3_EXECUTABLE}" "${CMAKE_SOURCE_DIR}/scripts/check_masstree_tx_component.py"
        --engine --cargo "${MAKO_NATIVE_CARGO}" ${_native_profile_flags}
        --output "${CMAKE_BINARY_DIR}/masstree-engine-dependencies.json"
    DEPENDS native_storage_source_audit
    WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}" USES_TERMINAL VERBATIM)
add_custom_target(masstree_engine_tests
    COMMAND "${Python3_EXECUTABLE}" -m unittest discover
        -s scripts/tests -p test_masstree_tx_component.py
    COMMAND "${CMAKE_COMMAND}" -E env ${MAKO_NATIVE_CARGO_ENV}
        "${Python3_EXECUTABLE}" "${CMAKE_SOURCE_DIR}/scripts/run_native_rust_tests.py"
        --cargo "${MAKO_NATIVE_CARGO}" --manifest "${_cargo_manifest}"
        --package masstree --package mtree-sys ${_native_profile_flags}
    COMMAND "${CMAKE_COMMAND}" -E env ${MAKO_NATIVE_CARGO_ENV}
        "${MAKO_NATIVE_CARGO}" test --locked --manifest-path "${_cargo_manifest}"
        -p masstree -p mtree-sys ${_native_profile_flags} --doc
    DEPENDS masstree_engine_build
    WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}" USES_TERMINAL VERBATIM)
add_custom_target(masstree_engine_quality
    COMMAND "${CMAKE_COMMAND}" -E env ${MAKO_NATIVE_CARGO_ENV}
        "${MAKO_NATIVE_CARGO}" clippy --locked --manifest-path "${_cargo_manifest}"
        -p masstree -p mtree-sys --all-targets --no-deps -- -D warnings
    DEPENDS masstree_engine_build
    WORKING_DIRECTORY "${CMAKE_SOURCE_DIR}" USES_TERMINAL VERBATIM)
enable_testing()
add_test(NAME masstree_engine_component
    COMMAND "${CMAKE_COMMAND}" --build "${CMAKE_BINARY_DIR}" --target masstree_engine_tests)
set_tests_properties(masstree_engine_component PROPERTIES LABELS "masstree-engine" TIMEOUT 900)
