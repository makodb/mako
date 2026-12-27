// Native index observation/insert contract for pointer-valued adapters.
// Allocation callbacks run in C++; this interface never calls into Rust.
#pragma once
#include "mtree_abi.h"
#pragma GCC visibility push(hidden)
#ifdef __cplusplus
extern "C" {
#endif
// Leaf addresses are private observation handles. Row directories only insert:
// leaves are never removed, and the owning tree stays alive until every Rust
// row/predicate handle is gone. No RCU guard crosses a transaction/RPC wait.
struct mt_leaf_stamp {
  const void *leaf;
  uint64_t version;
};
enum { MT_ROW_NEW_LEAVES = 130 }; // 1024-byte key / 8-byte trie slices + split
struct mt_row_insertion {
  struct mt_leaf_stamp before, after;
  size_t new_count;
  struct mt_leaf_stamp new_leaves[MT_ROW_NEW_LEAVES];
};
// Private index operations, implemented beside the native worker/RCU ownership.
mt_status mako_row_index_find(mt_tree *, mt_thread *, const void *, size_t,
                              uint64_t *, struct mt_leaf_stamp *) noexcept;
mt_status mako_row_index_insert(mt_tree *, mt_thread *, const void *, size_t,
                                void *, mt_status (*)(void *, uint64_t *),
                                uint64_t *, struct mt_row_insertion *) noexcept;
mt_status mako_row_index_check(struct mt_leaf_stamp) noexcept;
mt_status mako_row_index_seal(mt_tree *) noexcept;
mt_status mako_row_index_scan(mt_tree *, mt_thread *, mt_scan_direction,
                              const struct mt_scan_bound *,
                              const struct mt_scan_bound *, uint64_t *, size_t,
                              size_t, struct mt_leaf_stamp *, size_t, size_t *,
                              size_t *, uint32_t *) noexcept;
#ifdef __cplusplus
}
#endif
#pragma GCC visibility pop
