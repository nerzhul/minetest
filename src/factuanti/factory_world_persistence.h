// Factuanti / Luanti — Engine world-persistence FFI (plan 13, increment 1b).
// SPDX-License-Identifier: LGPL-2.1-or-later
//
// C ABI over the unified Rust `WorldStorage` engine (`<world>/world.sqlite`),
// implemented in `factory_rust/src/world_storage/ffi.rs`. The per-database API
// (map / players / auth / mod-storage) masks the single-database unification,
// so each engine consumer calls its own database's functions.
//
// Memory contract (mirrors the Rust side):
// - Simple getters write into CALLER buffers (`out`/`out_cap`/`out_len`).
// - Variable-length returns (`FactoryWorldAuthEntry`, `FactoryWorldLoadedPlayer`,
//   `FactoryWorldStringList`) are allocated by RUST; the caller MUST release them
//   with the matching `factory_world_*_free`. Never free these with `delete`/`free`.
// - Status: 0 = ok, 1 = invalid, 2 = I/O error, -2 = absent (not an error),
//   -3 = buffer too small (`*out_len` is set to the required size; retry with
//   a buffer of at least that many bytes).
//
// The handle (`WorldHandle`) is opaque; open with `factory_world_open`, release
// with `factory_world_destroy`.

#pragma once

#include <cstdint>

extern "C" {

/// Opaque unified world-storage handle.
struct WorldHandle;

/// Open `<savedir>/world.sqlite` (created on a fresh world; the combined
/// schema is applied idempotently on every open).
/// Returns a handle, or null on failure. `synchronous` matches the
/// `sqlite_synchronous` setting (0=OFF,1=NORMAL,2=FULL,3=EXTRA).
WorldHandle *factory_world_open(const char *savedir, uint32_t synchronous);

/// Close + free a handle (null-safe).
void factory_world_destroy(WorldHandle *handle);

// --- Map (voxel blocks) -----------------------------------------------------

/// Write a block. `data`/`len` are the serialized block bytes.
int32_t factory_world_map_save_block(WorldHandle *handle, int16_t x, int16_t y,
	int16_t z, const uint8_t *data, size_t len);

/// Load a block into the caller's `out` buffer (>= `out_cap` bytes when the
/// result is 0). Sets `*out_len`. Returns -2 (ABSENT) if no such block, or -3
/// (SIZE) with `*out_len` = required size if `out_cap` is too small.
int32_t factory_world_map_load_block(WorldHandle *handle, int16_t x, int16_t y,
	int16_t z, uint8_t *out, size_t out_cap, size_t *out_len);

/// Delete a block. Returns 0 if removed, -2 (ABSENT) if it did not exist.
int32_t factory_world_map_delete_block(WorldHandle *handle, int16_t x,
	int16_t y, int16_t z);

/// Two-pass list of block positions into caller-allocated parallel arrays.
/// Pass 1: `xs`/`ys`/`zs` null, `count_cap` 0 -> reads `*out_count` (total).
/// Pass 2: provide arrays of `count_cap` slots -> writes min(total, count_cap),
/// returns that count. Returns a NEGATIVE code on error (a count is never
/// negative); `*out_count` is zeroed on error, so a failed pass yields an
/// empty list, never a stale count.
int32_t factory_world_map_list_blocks(WorldHandle *handle, int16_t *xs,
	int16_t *ys, int16_t *zs, size_t count_cap, size_t *out_count);

// --- Mod storage ------------------------------------------------------------

/// Write one (key, value) BLOB pair for a mod.
int32_t factory_world_modstorage_set(WorldHandle *handle, const char *modname,
	const uint8_t *key, size_t key_len, const uint8_t *value, size_t value_len);

/// Read one value into the caller's `out` buffer; sets `*out_len`. -2 if
/// absent, -3 (SIZE) with `*out_len` = required size if `out_cap` is too small.
int32_t factory_world_modstorage_get(WorldHandle *handle, const char *modname,
	const uint8_t *key, size_t key_len, uint8_t *out, size_t out_cap,
	size_t *out_len);

/// Whether a key exists for a mod. 0 = yes, -2 = no.
int32_t factory_world_modstorage_has(WorldHandle *handle, const char *modname,
	const uint8_t *key, size_t key_len);

/// Remove one key. 0 if removed, -2 if absent.
int32_t factory_world_modstorage_remove(WorldHandle *handle, const char *modname,
	const uint8_t *key, size_t key_len);

/// Remove every key of a mod. 0 if any removed, -2 if none.
int32_t factory_world_modstorage_remove_mod(WorldHandle *handle,
	const char *modname);

/// A Rust-owned byte blob / list / mod entry (bulk mod-storage reads).
struct FactoryWorldBlob {
	uint8_t *data; // Rust-owned; len bytes
	size_t len;
};

/// A Rust-owned list of byte blobs; free with factory_world_modstorage_free_keys.
struct FactoryWorldBlobList {
	uint32_t count;
	struct FactoryWorldBlob *items; // count entries
};

/// A Rust-owned mod-storage (key, value) pair.
struct FactoryWorldModEntry {
	struct FactoryWorldBlob key;
	struct FactoryWorldBlob value;
};

/// A Rust-owned list of mod-storage entries; free with
/// factory_world_modstorage_free_entries.
struct FactoryWorldModEntryList {
	uint32_t count;
	struct FactoryWorldModEntry *entries; // count entries
};

/// Read all (key, value) pairs for a mod (Rust-owned; free with
/// factory_world_modstorage_free_entries). Keys/values are byte-safe.
int32_t factory_world_modstorage_get_entries(WorldHandle *handle,
	const char *modname, struct FactoryWorldModEntryList *out);

/// Free a `FactoryWorldModEntryList` from factory_world_modstorage_get_entries.
void factory_world_modstorage_free_entries(struct FactoryWorldModEntryList *list);

/// Read all keys for a mod (Rust-owned; free with
/// factory_world_modstorage_free_keys).
int32_t factory_world_modstorage_get_keys(WorldHandle *handle,
	const char *modname, struct FactoryWorldBlobList *out);

/// Free a `FactoryWorldBlobList` from factory_world_modstorage_get_keys.
void factory_world_modstorage_free_keys(struct FactoryWorldBlobList *list);

/// List every mod name (Rust-owned; free with factory_world_string_list_free).
int32_t factory_world_modstorage_list_mods(WorldHandle *handle,
	struct FactoryWorldStringList *out);

// --- Rust-owned string list -------------------------------------------------

/// A Rust-allocated list of NUL-terminated strings.
struct FactoryWorldStringList {
	uint32_t count;
	char **items; // count entries; each owned by Rust
};

/// Free a `FactoryWorldStringList` returned by a `*_list` call.
void factory_world_string_list_free(struct FactoryWorldStringList *list);

// --- Auth -------------------------------------------------------------------

/// A Rust-owned auth entry. `name`/`password`/`privs` are Rust-allocated;
/// release with `factory_world_auth_free`. The struct itself is caller-owned.
struct FactoryWorldAuthEntry {
	uint64_t id;
	char *name;     // Rust-owned
	char *password; // Rust-owned
	int64_t last_login;
	uint32_t priv_count;
	char **privs; // priv_count Rust-owned strings
};

/// Read one account + its privileges. -2 if the name is unknown.
int32_t factory_world_auth_get(WorldHandle *handle, const char *name,
	struct FactoryWorldAuthEntry *out);

/// Free the Rust-allocated strings/privileges of an entry from
/// `factory_world_auth_get` (the struct memory belongs to the caller).
void factory_world_auth_free(struct FactoryWorldAuthEntry *entry);

/// A caller-provided flat auth input (create/save).
struct FactoryWorldAuthInput {
	const char *name;
	const char *password;
	int64_t last_login;
	uint32_t priv_count;
	const char **privs; // priv_count NUL-terminated strings
};

/// Create an account; the autoincrement id is written to `*out_id`.
int32_t factory_world_auth_create(WorldHandle *handle,
	const struct FactoryWorldAuthInput *input, uint64_t *out_id);

/// Update an existing account (by `id`) + rewrite its privileges.
int32_t factory_world_auth_save(WorldHandle *handle, uint64_t id,
	const struct FactoryWorldAuthInput *input);

/// Delete an account. 0 if removed, -2 if absent.
int32_t factory_world_auth_delete(WorldHandle *handle, const char *name);

/// List account names, descending (Rust-owned; free with
/// factory_world_string_list_free).
int32_t factory_world_auth_list_names(WorldHandle *handle,
	struct FactoryWorldStringList *out);

/// No-op auth reload (interface parity; SQLite needs no reload).
int32_t factory_world_auth_reload(WorldHandle *handle);

// --- Players ----------------------------------------------------------------

/// A caller-provided flat inventory list. `item_data`/`item_lens` parallel
/// `item_slots`; each item is the serialized `ItemStack` bytes.
struct FactoryWorldInventory {
	int32_t inv_id;
	int32_t width;
	const char *name; // NUL-terminated list name
	int32_t size;
	uint32_t item_count;
	const int32_t *item_slots;      // item_count slot ids
	const uint8_t *const *item_data; // item_count serialized-item pointers
	const size_t *item_lens;         // item_count lengths
};

/// A caller-provided flat player.
struct FactoryWorldPlayer {
	const char *name;
	double pitch;
	double yaw;
	double x;
	double y;
	double z;
	int64_t hp;
	int64_t breath;
	uint32_t inventory_count;
	const struct FactoryWorldInventory *inventories;
	uint32_t meta_count;
	const char *const *meta_keys;   // meta_count NUL-terminated keys
	const char *const *meta_values; // meta_count NUL-terminated values
};

/// Save a player from the flat struct (replaces its inventories + metadata).
int32_t factory_world_player_save(WorldHandle *handle,
	const struct FactoryWorldPlayer *player);

/// Remove a player. 0 if removed, -2 if absent.
int32_t factory_world_player_remove(WorldHandle *handle, const char *name);

/// List player names (Rust-owned; free with factory_world_string_list_free).
int32_t factory_world_player_list(WorldHandle *handle,
	struct FactoryWorldStringList *out);

/// A Rust-owned loaded inventory (arrays + items Rust-allocated).
struct FactoryWorldLoadedInventory {
	int32_t inv_id;
	int32_t width;
	char *name; // Rust-owned
	int32_t size;
	uint32_t item_count;
	int32_t *item_slots;       // item_count; Rust-owned
	uint8_t **item_data;       // item_count; Rust-owned byte blobs
	size_t *item_lens;         // item_count; Rust-owned
};

/// A Rust-owned loaded player. Every pointer/array is Rust-allocated; release
/// with `factory_world_player_load_free`. The struct itself is caller-owned.
struct FactoryWorldLoadedPlayer {
	double pitch;
	double yaw;
	double x;
	double y;
	double z;
	int64_t hp;
	int64_t breath;
	uint32_t inventory_count;
	struct FactoryWorldLoadedInventory *inventories; // Rust-owned
	uint32_t meta_count;
	char **meta_keys;   // meta_count Rust-owned
	char **meta_values; // meta_count Rust-owned
};

/// Load a player into the caller's `out` struct (Rust-allocated contents);
/// -2 if the player is absent. On 0, the caller must
/// `factory_world_player_load_free(out)`.
int32_t factory_world_player_load(WorldHandle *handle, const char *name,
	struct FactoryWorldLoadedPlayer *out);

/// Free a `FactoryWorldLoadedPlayer` from `factory_world_player_load`.
void factory_world_player_load_free(struct FactoryWorldLoadedPlayer *player);

} // extern "C"