// Private storage ABI. Only the safe Rust handle module may call this API.
// All handles are native allocations, never IDs into a second row index.
#pragma once
#pragma GCC visibility push(hidden)
#include "mtree_index.h"
#ifdef __cplusplus
extern "C" {
#endif
uint64_t mako_rows_abi(void) noexcept;
struct mt_rows;
struct mt_row_budget;
struct mt_row;
struct mt_value;
struct mt_write;
// Native ABI structs carry full-width fields; persistent codecs never copy padding.
struct mt_timestamp { uint64_t physical_us; uint32_t logical; uint32_t origin; };
struct mt_commit_time { struct mt_timestamp timestamp; uint32_t epoch; };
struct mt_row_view {
  const unsigned char *data;
  size_t size;
  uint64_t version;
  struct mt_commit_time commit_time;
  uint32_t present;
};
struct mt_visibility {
  uint32_t term;
  struct mt_timestamp stable[10]; // Maximum HLC denotes unknown.
  struct mt_timestamp failed; // Maximum HLC denotes no failure bound.
};
mt_status mako_row_budget_create(uint64_t, struct mt_row_budget **) noexcept;
void mako_row_budget_drop(struct mt_row_budget *) noexcept;
uint64_t mako_row_budget_used(const struct mt_row_budget *) noexcept;
uint64_t mako_row_budget_publication(const struct mt_row_budget *) noexcept;
void mako_row_budget_retain_from(struct mt_row_budget *, uint64_t) noexcept;
mt_status mako_row_read_at(struct mt_rows *, struct mt_row *, uint64_t,
                          struct mt_value **, struct mt_row_view *) noexcept;
mt_status mako_rows_create(struct mt_row_budget *, uint64_t max_rows,
                           uint64_t max_keys, struct mt_rows **) noexcept;
void mako_rows_bind(struct mt_rows *, mt_tree *) noexcept;
void mako_rows_destroy(struct mt_rows *) noexcept;
mt_status mako_rows_resolve(struct mt_rows *, mt_thread *, const void *, size_t,
                            struct mt_row **,
                            struct mt_row_insertion *) noexcept;
mt_status mako_rows_find(struct mt_rows *, mt_thread *, const void *, size_t,
                         struct mt_row **, struct mt_leaf_stamp *) noexcept;
// Lookup failures are returned directly. A row-read failure is deferred so STO
// can honor an existing transaction-local write before consulting native bytes.
mt_status mako_rows_lookup_read(struct mt_rows *, mt_thread *, const void *, size_t,
    const struct mt_visibility *, struct mt_row **, struct mt_leaf_stamp *,
    struct mt_value **, struct mt_row_view *, mt_status *) noexcept;
mt_status mako_rows_lookup_copy(struct mt_rows *, mt_thread *, const void *, size_t,
    unsigned char *, size_t, struct mt_row **, struct mt_leaf_stamp *,
    struct mt_row_view *, mt_status *) noexcept;
uint64_t mako_rows_generation(const struct mt_rows *) noexcept;
uint64_t mako_rows_count(const struct mt_rows *) noexcept;
void mako_rows_floor(struct mt_rows *, struct mt_timestamp) noexcept;
void mako_row_key(const struct mt_row *, const unsigned char **,
                  size_t *) noexcept;
// The safe handle layer proves that each row belongs to the supplied live
// table before calling these private entry points. No row stores a backpointer.
mt_status mako_row_read(struct mt_rows *, struct mt_row *, uint32_t owner,
                        const struct mt_visibility *, uint32_t checkpoint,
                        struct mt_value **, struct mt_row_view *) noexcept;
// Copies a stable latest row using atomic embedded bytes or the pinning latch.
// On BUFFER_TOO_SMALL, view.size reports the required capacity; no bytes copy.
mt_status mako_row_copy(struct mt_rows *, struct mt_row *, unsigned char *, size_t,
                        struct mt_row_view *) noexcept;
mt_status mako_value_new(const void *, size_t, uint32_t present,
                         struct mt_value **, struct mt_row_view *) noexcept;
struct mt_value *mako_value_clone(const struct mt_value *) noexcept;
void mako_value_drop(struct mt_value *) noexcept;
mt_status mako_row_check(struct mt_rows *, struct mt_row *, uint64_t version,
                         uint32_t owner) noexcept;
mt_status mako_row_lock(struct mt_rows *, struct mt_row *, uint32_t owner) noexcept;
// owner=0 allocates private scratch before acquisition; otherwise require the
// retained owner. Neither case publishes. Installation always checks a guard.
mt_status mako_write_prepare(struct mt_rows *, struct mt_row *, uint32_t owner,
                             const struct mt_value *,
                             struct mt_write **) noexcept;
void mako_write_drop(struct mt_write *) noexcept;
mt_status mako_row_install(struct mt_rows *, struct mt_row *, uint32_t owner, struct mt_write *,
                           uint64_t version, struct mt_commit_time commit_time) noexcept;
mt_status mako_row_unlock(struct mt_rows *, struct mt_row *, uint32_t owner,
                          uint32_t disposition) noexcept;
#ifdef __cplusplus
}
#endif

#pragma GCC visibility pop
