// FFI surface for the unified world storage (plan 13, increment 1b).
//
// A flat C ABI over the single `WorldStorage` handle. The per-database API
// (map / players / auth / mod-storage) masks the unification: each C++ consumer
// keeps calling its own database's functions, all routed to the one
// `<world>/world.sqlite`. No C++ object pointers cross this boundary.
//
// Memory conventions (the part that must not be got wrong):
// - Simple getters write into CALLER buffers (`out`/`out_cap`/`out_len`); Rust
//   never returns a pointer into memory it does not own.
// - Variable-length returns (auth entry, loaded player, string lists) are owned
//   by RUST: it allocates NUL-terminated copies + raw arrays, hands back
//   pointers and counts, and the caller MUST release them with the matching
//   `factory_world_*_free`. Arrays are allocated with `Layout::array::<T>(n)`
//   and freed with the SAME layout (never a boxed-slice fat pointer cast to a
//   thin C pointer -- that loses the length and is undefined to reconstruct).
//   Every allocated element (CString, byte blob) is dropped by its free.
// - Functions return an int32 status: 0 = ok, 1 = invalid, 2 = I/O error,
//   -2 = absent. No panic escapes (`catch_unwind`).

use super::{
    auth::AuthEntry,
    players::{InventorySave, PlayerLoadData, PlayerSaveData},
    WorldStorage,
};
use rusqlite::Connection;
use std::alloc::{alloc, dealloc, Layout};
use std::ffi::{c_char, c_int, CStr, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::ptr;

const OK: c_int = 0;
const ERR_INVALID: c_int = 1;
const ERR_IO: c_int = 2;
const ABSENT: c_int = -2;
/// Buffer too small: `*out_len` is set to the required size; the caller may
/// retry with a buffer of at least that many bytes (two-pass).
const SIZE: c_int = -3;

/// Opaque handle to a unified world storage, owned by the caller.
pub struct WorldHandle {
    storage: WorldStorage,
}

unsafe fn c_str(p: *const c_char) -> Option<String> {
    if p.is_null() {
        return None;
    }
    CStr::from_ptr(p).to_str().ok().map(|s| s.to_string())
}

fn alloc_cstring(s: &str) -> Option<*mut c_char> {
    CString::new(s).ok().map(|c| c.into_raw())
}

// ---------------------------------------------------------------------------
// Handle lifecycle
// ---------------------------------------------------------------------------

/// Open `<savedir>/world.sqlite` (created on a fresh world).
///
/// # Safety
/// `savedir` is a valid NUL-terminated UTF-8 path.
#[no_mangle]
pub unsafe extern "C" fn factory_world_open(
    savedir: *const c_char,
    synchronous: u32,
) -> *mut WorldHandle {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(path) = c_str(savedir) else {
            return ptr::null_mut();
        };
        match WorldStorage::open(Path::new(&path), synchronous) {
            Ok(storage) => Box::into_raw(Box::new(WorldHandle { storage })),
            Err(_) => ptr::null_mut(),
        }
    }))
    .unwrap_or(ptr::null_mut())
}

/// # Safety
/// `handle` is null or was returned by `factory_world_open` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_destroy(handle: *mut WorldHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

// ---------------------------------------------------------------------------
// Map (voxel blocks) -- caller-buffer getters.
// ---------------------------------------------------------------------------

/// # Safety
/// `handle` valid; `data` points to `len` readable bytes (null iff len == 0).
#[no_mangle]
pub unsafe extern "C" fn factory_world_map_save_block(
    handle: *mut WorldHandle,
    x: i16,
    y: i16,
    z: i16,
    data: *const u8,
    len: usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    if data.is_null() != (len == 0) {
        return ERR_INVALID;
    }
    let data = std::slice::from_raw_parts(data, len);
    match h.storage.save_block(x, y, z, data) {
        Ok(()) => OK,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `out` writable for `out_cap` bytes when returning OK.
#[no_mangle]
pub unsafe extern "C" fn factory_world_map_load_block(
    handle: *mut WorldHandle,
    x: i16,
    y: i16,
    z: i16,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    match h.storage.load_block(x, y, z) {
        Ok(Some(bytes)) => {
            if bytes.len() > out_cap {
                if !out_len.is_null() {
                    *out_len = bytes.len();
                }
                return SIZE;
            }
            if !out.is_null() && !bytes.is_empty() {
                ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
            }
            if !out_len.is_null() {
                *out_len = bytes.len();
            }
            OK
        }
        Ok(None) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_world_map_delete_block(
    handle: *mut WorldHandle,
    x: i16,
    y: i16,
    z: i16,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    match h.storage.delete_block(x, y, z) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// Two-pass list into caller-allocated parallel i16 arrays.
///
/// # Safety
/// `handle` valid; `xs`/`ys`/`zs` are null or point to `count_cap` writable
/// i16 slots each.
#[no_mangle]
pub unsafe extern "C" fn factory_world_map_list_blocks(
    handle: *mut WorldHandle,
    xs: *mut i16,
    ys: *mut i16,
    zs: *mut i16,
    count_cap: usize,
    out_count: *mut usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let blocks = match h.storage.list_blocks() {
        Ok(b) => b,
        Err(_) => return ERR_IO,
    };
    if !out_count.is_null() {
        *out_count = blocks.len();
    }
    let n = blocks.len().min(count_cap);
    for (i, &(x, y, z)) in blocks.iter().take(n).enumerate() {
        if !xs.is_null() {
            *xs.add(i) = x;
        }
        if !ys.is_null() {
            *ys.add(i) = y;
        }
        if !zs.is_null() {
            *zs.add(i) = z;
        }
    }
    n as c_int
}

// ---------------------------------------------------------------------------
// Mod storage -- caller-buffer getters.
// ---------------------------------------------------------------------------

/// # Safety
/// `handle` valid; `modname` NUL-terminated; `key`/`value` point to `*_len`
/// readable bytes (null iff len == 0).
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_set(
    handle: *mut WorldHandle,
    modname: *const c_char,
    key: *const u8,
    key_len: usize,
    value: *const u8,
    value_len: usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if (key.is_null() && key_len > 0) || (value.is_null() && value_len > 0) {
        return ERR_INVALID;
    }
    let key = std::slice::from_raw_parts(key, key_len);
    let value = std::slice::from_raw_parts(value, value_len);
    match h.storage.set_mod_entry(&modname, key, value) {
        Ok(()) => OK,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `modname` NUL-terminated; `key` points to `key_len` bytes;
/// `out` writable for `out_cap` bytes when returning OK.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_get(
    handle: *mut WorldHandle,
    modname: *const c_char,
    key: *const u8,
    key_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if key.is_null() && key_len > 0 {
        return ERR_INVALID;
    }
    let key = std::slice::from_raw_parts(key, key_len);
    match h.storage.get_mod_entry(&modname, key) {
        Ok(Some(bytes)) => {
            if bytes.len() > out_cap {
                if !out_len.is_null() {
                    *out_len = bytes.len();
                }
                return SIZE;
            }
            if !out.is_null() && !bytes.is_empty() {
                ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len());
            }
            if !out_len.is_null() {
                *out_len = bytes.len();
            }
            OK
        }
        Ok(None) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `modname`/`key` valid per counts.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_has(
    handle: *mut WorldHandle,
    modname: *const c_char,
    key: *const u8,
    key_len: usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if key.is_null() && key_len > 0 {
        return ERR_INVALID;
    }
    let key = std::slice::from_raw_parts(key, key_len);
    match h.storage.has_mod_entry(&modname, key) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `modname`/`key` valid per counts.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_remove(
    handle: *mut WorldHandle,
    modname: *const c_char,
    key: *const u8,
    key_len: usize,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if key.is_null() && key_len > 0 {
        return ERR_INVALID;
    }
    let key = std::slice::from_raw_parts(key, key_len);
    match h.storage.remove_mod_entry(&modname, key) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `modname` NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_remove_mod(
    handle: *mut WorldHandle,
    modname: *const c_char,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    match h.storage.remove_mod_entries(&modname) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

// ---------------------------------------------------------------------------
// Rust-owned string list (list_mods / list_names / player_list).
// ---------------------------------------------------------------------------

/// A Rust-allocated list of NUL-terminated strings; free with
/// `factory_world_string_list_free`.
#[repr(C)]
pub struct FactoryWorldStringList {
    pub count: u32,
    pub items: *mut *mut c_char,
}

/// Allocate + fill a Rust-owned string list. Returns false (leaving `out`
/// empty) if any string contains an interior NUL.
unsafe fn write_string_list(list: &[String], out: *mut FactoryWorldStringList) -> bool {
    let count = list.len();
    let o = &mut *out;
    o.count = 0;
    o.items = ptr::null_mut();
    if count == 0 {
        return true;
    }
    let Ok(layout) = Layout::array::<*mut c_char>(count) else {
        return false;
    };
    let arr = unsafe { alloc(layout) as *mut *mut c_char };
    for i in 0..count {
        *arr.add(i) = ptr::null_mut();
    }
    for (i, s) in list.iter().enumerate() {
        match alloc_cstring(s) {
            Some(p) => *arr.add(i) = p,
            None => {
                for j in 0..=i {
                    let p = *arr.add(j);
                    if !p.is_null() {
                        drop(CString::from_raw(p));
                    }
                }
                dealloc(arr as *mut u8, layout);
                return false;
            }
        }
    }
    o.count = count as u32;
    o.items = arr;
    true
}

/// Free a `FactoryWorldStringList` returned by a `*_list` FFI call.
///
/// # Safety
/// `list` was returned by a world FFI `*_list` function and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_string_list_free(list: *mut FactoryWorldStringList) {
    if list.is_null() {
        return;
    }
    let o = &mut *list;
    let count = o.count as usize;
    if count > 0 && !o.items.is_null() {
        if let Ok(layout) = Layout::array::<*mut c_char>(count) {
            for i in 0..count {
                let p = *o.items.add(i);
                if !p.is_null() {
                    drop(CString::from_raw(p));
                }
            }
            dealloc(o.items as *mut u8, layout);
        }
    }
    o.count = 0;
    o.items = ptr::null_mut();
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_list_mods(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.list_mods() {
        Ok(mods) if write_string_list(&mods, out) => OK,
        Ok(_) => ERR_INVALID,
        Err(_) => ERR_IO,
    }
}

// ---------------------------------------------------------------------------
// Mod-storage bulk reads (Rust-owned byte blobs).
// ---------------------------------------------------------------------------

/// A Rust-owned byte blob.
#[repr(C)]
pub struct FactoryWorldBlob {
    pub data: *mut u8,
    pub len: usize,
}

/// A Rust-owned list of byte blobs; free with the matching `*_free`.
#[repr(C)]
pub struct FactoryWorldBlobList {
    pub count: u32,
    pub items: *mut FactoryWorldBlob,
}

/// A Rust-owned mod-storage (key, value) pair.
#[repr(C)]
pub struct FactoryWorldModEntry {
    pub key: FactoryWorldBlob,
    pub value: FactoryWorldBlob,
}

/// A Rust-owned list of mod-storage entries; free with
/// `factory_world_modstorage_free_entries`.
#[repr(C)]
pub struct FactoryWorldModEntryList {
    pub count: u32,
    pub entries: *mut FactoryWorldModEntry,
}

unsafe fn write_blob_list(blobs: &[Vec<u8>], out: *mut FactoryWorldBlobList) -> bool {
    let count = blobs.len();
    let o = &mut *out;
    o.count = 0;
    o.items = ptr::null_mut();
    if count == 0 {
        return true;
    }
    let Ok(layout) = Layout::array::<FactoryWorldBlob>(count) else {
        return false;
    };
    let arr = alloc(layout) as *mut FactoryWorldBlob;
    for i in 0..count {
        ptr::write(
            arr.add(i),
            FactoryWorldBlob {
                data: ptr::null_mut(),
                len: 0,
            },
        );
    }
    for (i, b) in blobs.iter().enumerate() {
        *arr.add(i) = FactoryWorldBlob {
            data: alloc_bytes(b),
            len: b.len(),
        };
    }
    o.count = count as u32;
    o.items = arr;
    true
}

unsafe fn free_blob_list(list: *mut FactoryWorldBlobList) {
    if list.is_null() {
        return;
    }
    let o = &mut *list;
    let count = o.count as usize;
    if count > 0 && !o.items.is_null() {
        if let Ok(layout) = Layout::array::<FactoryWorldBlob>(count) {
            for i in 0..count {
                let blob = &mut *o.items.add(i);
                if !blob.data.is_null() {
                    if let Ok(bl) = Layout::from_size_align(blob.len, 1) {
                        dealloc(blob.data, bl);
                    }
                    blob.data = ptr::null_mut();
                }
            }
            dealloc(o.items as *mut u8, layout);
        }
    }
    o.count = 0;
    o.items = ptr::null_mut();
}

/// Read all (key, value) pairs for a mod (Rust-owned; free with
/// `factory_world_modstorage_free_entries`).
///
/// # Safety
/// `handle` valid; `modname` NUL-terminated; `out` writable; on OK the caller
/// must `factory_world_modstorage_free_entries(out)`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_get_entries(
    handle: *mut WorldHandle,
    modname: *const c_char,
    out: *mut FactoryWorldModEntryList,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.get_mod_entries(&modname) {
        Ok(entries) => {
            let count = entries.len();
            let o = &mut *out;
            o.count = 0;
            o.entries = ptr::null_mut();
            if count == 0 {
                return OK;
            }
            let Ok(layout) = Layout::array::<FactoryWorldModEntry>(count) else {
                return ERR_INVALID;
            };
            let arr = alloc(layout) as *mut FactoryWorldModEntry;
            for i in 0..count {
                ptr::write(
                    arr.add(i),
                    FactoryWorldModEntry {
                        key: FactoryWorldBlob {
                            data: ptr::null_mut(),
                            len: 0,
                        },
                        value: FactoryWorldBlob {
                            data: ptr::null_mut(),
                            len: 0,
                        },
                    },
                );
            }
            for (i, (k, v)) in entries.iter().enumerate() {
                *arr.add(i) = FactoryWorldModEntry {
                    key: FactoryWorldBlob {
                        data: alloc_bytes(k),
                        len: k.len(),
                    },
                    value: FactoryWorldBlob {
                        data: alloc_bytes(v),
                        len: v.len(),
                    },
                };
            }
            o.count = count as u32;
            o.entries = arr;
            OK
        }
        Err(_) => ERR_IO,
    }
}

/// Free a `FactoryWorldModEntryList` from `factory_world_modstorage_get_entries`.
///
/// # Safety
/// `list` was returned by `factory_world_modstorage_get_entries` and not freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_free_entries(
    list: *mut FactoryWorldModEntryList,
) {
    if list.is_null() {
        return;
    }
    let o = &mut *list;
    let count = o.count as usize;
    if count > 0 && !o.entries.is_null() {
        if let Ok(layout) = Layout::array::<FactoryWorldModEntry>(count) {
            for i in 0..count {
                let e = &mut *o.entries.add(i);
                for blob in [&mut e.key, &mut e.value] {
                    if !blob.data.is_null() {
                        if let Ok(bl) = Layout::from_size_align(blob.len, 1) {
                            dealloc(blob.data, bl);
                        }
                        blob.data = ptr::null_mut();
                    }
                }
            }
            dealloc(o.entries as *mut u8, layout);
        }
    }
    o.count = 0;
    o.entries = ptr::null_mut();
}

/// Read all keys for a mod (Rust-owned; free with
/// `factory_world_modstorage_free_keys`).
///
/// # Safety
/// `handle` valid; `modname` NUL-terminated; `out` writable; on OK the caller
/// must `factory_world_modstorage_free_keys(out)`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_get_keys(
    handle: *mut WorldHandle,
    modname: *const c_char,
    out: *mut FactoryWorldBlobList,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(modname) = c_str(modname) else {
        return ERR_INVALID;
    };
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.get_mod_keys(&modname) {
        Ok(keys) if write_blob_list(&keys, out) => OK,
        Ok(_) => ERR_INVALID,
        Err(_) => ERR_IO,
    }
}

/// Free a `FactoryWorldBlobList` from `factory_world_modstorage_get_keys`.
///
/// # Safety
/// `list` was returned by `factory_world_modstorage_get_keys` and not freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_free_keys(list: *mut FactoryWorldBlobList) {
    free_blob_list(list);
}

// ---------------------------------------------------------------------------
// Auth.
// ---------------------------------------------------------------------------

/// A Rust-owned auth entry; `name`/`password`/`privs` are allocated by Rust and
/// MUST be released with `factory_world_auth_free`. The struct itself is
/// caller-allocated (the `out` argument).
#[repr(C)]
pub struct FactoryWorldAuthEntry {
    pub id: u64,
    pub name: *mut c_char,
    pub password: *mut c_char,
    pub last_login: i64,
    pub priv_count: u32,
    pub privs: *mut *mut c_char,
}

/// # Safety
/// `handle` valid; `name` NUL-terminated; `out` writable; on OK the caller must
/// later `factory_world_auth_free(out)`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_get(
    handle: *mut WorldHandle,
    name: *const c_char,
    out: *mut FactoryWorldAuthEntry,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(name) = c_str(name) else {
        return ERR_INVALID;
    };
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.get_auth(&name) {
        Ok(Some(entry)) => {
            let o = &mut *out;
            o.id = entry.id;
            o.name = ptr::null_mut();
            o.password = ptr::null_mut();
            o.last_login = entry.last_login;
            o.priv_count = 0;
            o.privs = ptr::null_mut();
            match (alloc_cstring(&entry.name), alloc_cstring(&entry.password)) {
                (Some(n), Some(p)) => {
                    o.name = n;
                    o.password = p;
                    let mut privs: Vec<*mut c_char> = Vec::with_capacity(entry.privileges.len());
                    let mut ok = true;
                    for pr in &entry.privileges {
                        match alloc_cstring(pr) {
                            Some(pp) => privs.push(pp),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        o.priv_count = privs.len() as u32;
                        if !privs.is_empty() {
                            if let Ok(layout) = Layout::array::<*mut c_char>(privs.len()) {
                                let arr = alloc(layout) as *mut *mut c_char;
                                for (i, pp) in privs.into_iter().enumerate() {
                                    *arr.add(i) = pp;
                                }
                                o.privs = arr;
                            }
                        }
                        OK
                    } else {
                        factory_world_auth_free(out);
                        ERR_INVALID
                    }
                }
                _ => {
                    factory_world_auth_free(out);
                    ERR_INVALID
                }
            }
        }
        Ok(None) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// Free the Rust-allocated strings/privileges of a `FactoryWorldAuthEntry`.
///
/// # Safety
/// `entry` was returned by `factory_world_auth_get` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_free(entry: *mut FactoryWorldAuthEntry) {
    if entry.is_null() {
        return;
    }
    let o = &mut *entry;
    if !o.name.is_null() {
        drop(CString::from_raw(o.name));
        o.name = ptr::null_mut();
    }
    if !o.password.is_null() {
        drop(CString::from_raw(o.password));
        o.password = ptr::null_mut();
    }
    let count = o.priv_count as usize;
    if count > 0 && !o.privs.is_null() {
        if let Ok(layout) = Layout::array::<*mut c_char>(count) {
            for i in 0..count {
                let p = *o.privs.add(i);
                if !p.is_null() {
                    drop(CString::from_raw(p));
                }
            }
            dealloc(o.privs as *mut u8, layout);
        }
    }
    o.priv_count = 0;
    o.privs = ptr::null_mut();
}

/// A caller-provided flat auth input (create/save).
#[repr(C)]
pub struct FactoryWorldAuthInput {
    pub name: *const c_char,
    pub password: *const c_char,
    pub last_login: i64,
    pub priv_count: u32,
    pub privs: *const *const c_char,
}

unsafe fn auth_input_to_entry(input: &FactoryWorldAuthInput) -> Option<AuthEntry> {
    let name = c_str(input.name)?;
    let password = c_str(input.password)?;
    let mut privileges = Vec::with_capacity(input.priv_count as usize);
    if input.priv_count > 0 && !input.privs.is_null() {
        let slice = std::slice::from_raw_parts(input.privs, input.priv_count as usize);
        for p in slice {
            privileges.push(c_str(*p)?);
        }
    }
    Some(AuthEntry {
        id: 0,
        name,
        password,
        last_login: input.last_login,
        privileges,
    })
}

/// Create an account; the autoincrement id is written to `*out_id`.
///
/// # Safety
/// `handle` valid; `input` valid with NUL-terminated name/password/privs;
/// `out_id` writable when non-null.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_create(
    handle: *mut WorldHandle,
    input: *const FactoryWorldAuthInput,
    out_id: *mut u64,
) -> c_int {
    let Some(h) = handle.as_mut() else {
        return ERR_INVALID;
    };
    if input.is_null() {
        return ERR_INVALID;
    }
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread writes auth on
    // join while the Emerge threads load blocks.
    let _storage_guard = super::storage_lock();
    let Some(mut entry) = auth_input_to_entry(&*input) else {
        return ERR_INVALID;
    };
    match h.storage.create_auth(&mut entry) {
        Ok(()) => {
            if !out_id.is_null() {
                *out_id = entry.id;
            }
            OK
        }
        Err(_) => ERR_IO,
    }
}

/// Update an existing account (by `id`) + rewrite its privileges.
///
/// # Safety
/// `handle` valid; `input` valid with NUL-terminated name/password/privs.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_save(
    handle: *mut WorldHandle,
    id: u64,
    input: *const FactoryWorldAuthInput,
) -> c_int {
    let Some(h) = handle.as_mut() else {
        return ERR_INVALID;
    };
    if input.is_null() {
        return ERR_INVALID;
    }
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread writes auth
    // (privilege changes, session end) while the Emerge threads load/save.
    let _storage_guard = super::storage_lock();
    let Some(mut entry) = auth_input_to_entry(&*input) else {
        return ERR_INVALID;
    };
    entry.id = id;
    match h.storage.save_auth(&entry) {
        Ok(()) => OK,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `name` NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_delete(
    handle: *mut WorldHandle,
    name: *const c_char,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(name) = c_str(name) else {
        return ERR_INVALID;
    };
    match h.storage.delete_auth(&name) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_list_names(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.list_names() {
        Ok(names) if write_string_list(&names, out) => OK,
        Ok(_) => ERR_INVALID,
        Err(_) => ERR_IO,
    }
}

/// No-op auth reload for interface parity (the C++ `AuthDatabase::reload` is
/// empty for SQLite).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_reload(handle: *mut WorldHandle) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    h.storage.reload();
    OK
}

// ---------------------------------------------------------------------------
// Players.
// ---------------------------------------------------------------------------

/// A caller-provided flat inventory list (item bytes are the serialized
/// `ItemStack`; the C++ marshalling owns that serialization).
#[repr(C)]
pub struct FactoryWorldInventory {
    pub inv_id: i32,
    pub width: i32,
    pub name: *const c_char,
    pub size: i32,
    pub item_count: u32,
    pub item_slots: *const i32,
    pub item_data: *const *const u8,
    pub item_lens: *const usize,
}

/// A caller-provided flat player.
#[repr(C)]
pub struct FactoryWorldPlayer {
    pub name: *const c_char,
    pub pitch: f64,
    pub yaw: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hp: i64,
    pub breath: i64,
    pub inventory_count: u32,
    pub inventories: *const FactoryWorldInventory,
    pub meta_count: u32,
    pub meta_keys: *const *const c_char,
    pub meta_values: *const *const c_char,
}

unsafe fn player_input_to_data(p: &FactoryWorldPlayer) -> Option<PlayerSaveData> {
    let name = c_str(p.name)?;
    let mut inventories = Vec::with_capacity(p.inventory_count as usize);
    if p.inventory_count > 0 {
        let inv_slice = std::slice::from_raw_parts(p.inventories, p.inventory_count as usize);
        for inv in inv_slice {
            let inv_name = if inv.name.is_null() {
                String::new()
            } else {
                c_str(inv.name)?
            };
            let mut items = Vec::with_capacity(inv.item_count as usize);
            if inv.item_count > 0 {
                let slots = std::slice::from_raw_parts(inv.item_slots, inv.item_count as usize);
                let datas = std::slice::from_raw_parts(inv.item_data, inv.item_count as usize);
                let lens = std::slice::from_raw_parts(inv.item_lens, inv.item_count as usize);
                for (i, slot) in slots.iter().enumerate() {
                    if datas[i].is_null() {
                        return None;
                    }
                    items.push((
                        *slot,
                        std::slice::from_raw_parts(datas[i], lens[i]).to_vec(),
                    ));
                }
            }
            inventories.push(InventorySave {
                inv_id: inv.inv_id,
                width: inv.width,
                name: inv_name,
                size: inv.size,
                items,
            });
        }
    }
    let mut metadata = Vec::with_capacity(p.meta_count as usize);
    if p.meta_count > 0 {
        let keys = std::slice::from_raw_parts(p.meta_keys, p.meta_count as usize);
        let vals = std::slice::from_raw_parts(p.meta_values, p.meta_count as usize);
        for (i, k) in keys.iter().enumerate() {
            metadata.push((c_str(*k)?, c_str(vals[i])?));
        }
    }
    Some(PlayerSaveData {
        name,
        pitch: p.pitch,
        yaw: p.yaw,
        x: p.x,
        y: p.y,
        z: p.z,
        hp: p.hp,
        breath: p.breath,
        inventories,
        metadata,
    })
}

/// Save a player from the caller's flat struct.
///
/// # Safety
/// `handle` valid; `player` is a valid `FactoryWorldPlayer` with its arrays
/// populated per the stated counts.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_save(
    handle: *mut WorldHandle,
    player: *const FactoryWorldPlayer,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(h) = handle.as_mut() else {
            return ERR_INVALID;
        };
        if player.is_null() {
            return ERR_INVALID;
        }
        let Some(data) = player_input_to_data(&*player) else {
            return ERR_INVALID;
        };
        match h.storage.save_player(&data) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
}

/// # Safety
/// `handle` valid; `name` NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_remove(
    handle: *mut WorldHandle,
    name: *const c_char,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(name) = c_str(name) else {
        return ERR_INVALID;
    };
    match h.storage.remove_player(&name) {
        Ok(true) => OK,
        Ok(false) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_list(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.list_players() {
        Ok(names) if write_string_list(&names, out) => OK,
        Ok(_) => ERR_INVALID,
        Err(_) => ERR_IO,
    }
}

/// A Rust-owned loaded inventory (all arrays Rust-allocated).
#[repr(C)]
pub struct FactoryWorldLoadedInventory {
    pub inv_id: i32,
    pub width: i32,
    pub name: *mut c_char,
    pub size: i32,
    pub item_count: u32,
    pub item_slots: *mut i32,
    pub item_data: *mut *mut u8,
    pub item_lens: *mut usize,
}

/// A Rust-owned loaded player; all pointers/arrays are Rust-allocated and MUST
/// be released with `factory_world_player_load_free`. The struct itself is
/// caller-allocated.
#[repr(C)]
pub struct FactoryWorldLoadedPlayer {
    pub pitch: f64,
    pub yaw: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hp: i64,
    pub breath: i64,
    pub inventory_count: u32,
    pub inventories: *mut FactoryWorldLoadedInventory,
    pub meta_count: u32,
    pub meta_keys: *mut *mut c_char,
    pub meta_values: *mut *mut c_char,
}

fn alloc_bytes(bytes: &[u8]) -> *mut u8 {
    if bytes.is_empty() {
        return ptr::null_mut();
    }
    // SAFETY: caller guarantees a valid layout for `bytes.len()`; the block is
    // copied in immediately and freed by `factory_world_player_load_free` with
    // the matching `Layout::from_size_align(len, 1)`.
    let layout = Layout::from_size_align(bytes.len(), 1).unwrap();
    unsafe {
        let p = alloc(layout);
        ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        p
    }
}

unsafe fn write_loaded_player(data: &PlayerLoadData, out: *mut FactoryWorldLoadedPlayer) -> bool {
    let o = &mut *out;
    o.pitch = data.pitch;
    o.yaw = data.yaw;
    o.x = data.x;
    o.y = data.y;
    o.z = data.z;
    o.hp = data.hp;
    o.breath = data.breath;
    o.inventory_count = 0;
    o.inventories = ptr::null_mut();
    o.meta_count = 0;
    o.meta_keys = ptr::null_mut();
    o.meta_values = ptr::null_mut();

    if !data.inventories.is_empty() {
        let Ok(layout) = Layout::array::<FactoryWorldLoadedInventory>(data.inventories.len())
        else {
            return false;
        };
        let invs = alloc(layout) as *mut FactoryWorldLoadedInventory;
        for i in 0..data.inventories.len() {
            *invs.add(i) = ptr::read(&FactoryWorldLoadedInventory {
                inv_id: 0,
                width: 0,
                name: ptr::null_mut(),
                size: 0,
                item_count: 0,
                item_slots: ptr::null_mut(),
                item_data: ptr::null_mut(),
                item_lens: ptr::null_mut(),
            });
        }
        for (i, inv) in data.inventories.iter().enumerate() {
            let slot = &mut *invs.add(i);
            slot.inv_id = inv.inv_id;
            slot.width = inv.width;
            slot.size = inv.size;
            slot.name = match alloc_cstring(&inv.name) {
                Some(p) => p,
                None => {
                    factory_world_player_load_free(out);
                    return false;
                }
            };
            let n = inv.items.len();
            slot.item_count = n as u32;
            if n > 0 {
                // slots (i32 array)
                if let Ok(l) = Layout::array::<i32>(n) {
                    let p = alloc(l) as *mut i32;
                    for (j, (s, _)) in inv.items.iter().enumerate() {
                        *p.add(j) = *s;
                    }
                    slot.item_slots = p;
                }
                // lens (usize array) + data (blob array)
                if let Ok(l) = Layout::array::<usize>(n) {
                    let lp = alloc(l) as *mut usize;
                    for (j, (_, b)) in inv.items.iter().enumerate() {
                        *lp.add(j) = b.len();
                    }
                    slot.item_lens = lp;
                }
                if let Ok(l) = Layout::array::<*mut u8>(n) {
                    let dp = alloc(l) as *mut *mut u8;
                    for (j, (_, b)) in inv.items.iter().enumerate() {
                        *dp.add(j) = alloc_bytes(b);
                    }
                    slot.item_data = dp;
                }
            }
        }
        o.inventory_count = data.inventories.len() as u32;
        o.inventories = invs;
    }

    if !data.metadata.is_empty() {
        let m = data.metadata.len();
        if let Ok(l) = Layout::array::<*mut c_char>(m) {
            let kp = alloc(l) as *mut *mut c_char;
            let vp = alloc(l) as *mut *mut c_char;
            for (j, (k, v)) in data.metadata.iter().enumerate() {
                match (alloc_cstring(k), alloc_cstring(v)) {
                    (Some(kc), Some(vc)) => {
                        *kp.add(j) = kc;
                        *vp.add(j) = vc;
                    }
                    _ => {
                        factory_world_player_load_free(out);
                        return false;
                    }
                }
            }
            o.meta_keys = kp;
            o.meta_values = vp;
            o.meta_count = m as u32;
        }
    }
    true
}

/// Load a player into the caller's `out` struct (Rust-allocated contents).
///
/// # Safety
/// `handle` valid; `name` NUL-terminated; `out` writable; on OK the caller must
/// later `factory_world_player_load_free(out)`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_load(
    handle: *mut WorldHandle,
    name: *const c_char,
    out: *mut FactoryWorldLoadedPlayer,
) -> c_int {
    let Some(h) = handle.as_ref() else {
        return ERR_INVALID;
    };
    // Serialize the single sqlite connection (rusqlite's Connection is
    // !Sync — concurrent borrows panic): the server thread and the Emerge
    // threads both call these entries.
    let _storage_guard = super::storage_lock();
    let Some(name) = c_str(name) else {
        return ERR_INVALID;
    };
    if out.is_null() {
        return ERR_INVALID;
    }
    match h.storage.load_player(&name) {
        Ok(Some(data)) if write_loaded_player(&data, out) => OK,
        Ok(Some(_)) => ERR_INVALID,
        Ok(None) => ABSENT,
        Err(_) => ERR_IO,
    }
}

/// Free a `FactoryWorldLoadedPlayer` returned by `factory_world_player_load`.
///
/// # Safety
/// `player` was returned by `factory_world_player_load` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_load_free(player: *mut FactoryWorldLoadedPlayer) {
    if player.is_null() {
        return;
    }
    let o = &mut *player;
    let inv_count = o.inventory_count as usize;
    if inv_count > 0 && !o.inventories.is_null() {
        if let Ok(layout) = Layout::array::<FactoryWorldLoadedInventory>(inv_count) {
            for i in 0..inv_count {
                let inv = &mut *o.inventories.add(i);
                if !inv.name.is_null() {
                    drop(CString::from_raw(inv.name));
                    inv.name = ptr::null_mut();
                }
                let n = inv.item_count as usize;
                if n > 0 {
                    if !inv.item_slots.is_null() {
                        if let Ok(l) = Layout::array::<i32>(n) {
                            dealloc(inv.item_slots as *mut u8, l);
                        }
                        inv.item_slots = ptr::null_mut();
                    }
                    if !inv.item_lens.is_null() {
                        if let Ok(l) = Layout::array::<usize>(n) {
                            let lens = std::slice::from_raw_parts(inv.item_lens, n);
                            if !inv.item_data.is_null() {
                                if let Ok(dl) = Layout::array::<*mut u8>(n) {
                                    let datas = std::slice::from_raw_parts(inv.item_data, n);
                                    for (j, d) in datas.iter().enumerate() {
                                        if !d.is_null() && j < lens.len() {
                                            if let Ok(bl) = Layout::from_size_align(lens[j], 1) {
                                                dealloc(*d, bl);
                                            }
                                        }
                                    }
                                    dealloc(inv.item_data as *mut u8, dl);
                                }
                            }
                            dealloc(inv.item_lens as *mut u8, l);
                        }
                        inv.item_lens = ptr::null_mut();
                        inv.item_data = ptr::null_mut();
                    }
                }
            }
            dealloc(o.inventories as *mut u8, layout);
        }
    }
    let m = o.meta_count as usize;
    if m > 0 {
        if let Ok(l) = Layout::array::<*mut c_char>(m) {
            if !o.meta_keys.is_null() {
                for i in 0..m {
                    let p = *o.meta_keys.add(i);
                    if !p.is_null() {
                        drop(CString::from_raw(p));
                    }
                }
                dealloc(o.meta_keys as *mut u8, l);
                o.meta_keys = ptr::null_mut();
            }
            if !o.meta_values.is_null() {
                for i in 0..m {
                    let p = *o.meta_values.add(i);
                    if !p.is_null() {
                        drop(CString::from_raw(p));
                    }
                }
                dealloc(o.meta_values as *mut u8, l);
                o.meta_values = ptr::null_mut();
            }
        }
    }
    o.inventory_count = 0;
    o.inventories = ptr::null_mut();
    o.meta_count = 0;
}

/// Expose the raw connection for advanced/test use (increment 2 validation).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_world_connection_ptr(handle: *mut WorldHandle) -> *mut Connection {
    match handle.as_ref() {
        Some(h) => h.storage.connection() as *const Connection as *mut Connection,
        None => ptr::null_mut(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("factuanti_ws_ffi_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open(dir: &TempDir) -> *mut WorldHandle {
        let path = CString::new(dir.0.to_str().unwrap()).unwrap();
        unsafe { factory_world_open(path.as_ptr(), 2) }
    }

    #[test]
    fn map_round_trip_over_ffi() {
        let dir = TempDir::new("map");
        let h = open(&dir);
        assert!(!h.is_null());
        let data = b"a block".to_vec();
        assert_eq!(
            unsafe { factory_world_map_save_block(h, 1, 2, 3, data.as_ptr(), data.len()) },
            OK
        );
        let mut buf = vec![0u8; 64];
        let mut len = 0usize;
        assert_eq!(
            unsafe { factory_world_map_load_block(h, 1, 2, 3, buf.as_mut_ptr(), 64, &mut len) },
            OK
        );
        assert_eq!(&buf[..len], &data[..]);
        assert_eq!(
            unsafe { factory_world_map_load_block(h, 9, 9, 9, ptr::null_mut(), 0, &mut len) },
            ABSENT
        );
        assert_eq!(unsafe { factory_world_map_delete_block(h, 1, 2, 3) }, OK);
        // list: two-pass
        let mut count = 0usize;
        assert_eq!(
            unsafe {
                factory_world_map_list_blocks(
                    h,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    0,
                    &mut count,
                )
            },
            0
        );
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn auth_get_free_round_trip() {
        let dir = TempDir::new("auth");
        let h = open(&dir);
        let name = CString::new("nerzhul").unwrap();
        let pass = CString::new("hashed").unwrap();
        let privs = [CString::new("server").unwrap()];
        let input = FactoryWorldAuthInput {
            name: name.as_ptr(),
            password: pass.as_ptr(),
            last_login: 1000,
            priv_count: 1,
            privs: privs.as_ptr() as *const *const c_char,
        };
        let mut id = 0u64;
        assert_eq!(unsafe { factory_world_auth_create(h, &input, &mut id) }, OK);
        assert!(id > 0);

        let mut out: FactoryWorldAuthEntry = FactoryWorldAuthEntry {
            id: 0,
            name: ptr::null_mut(),
            password: ptr::null_mut(),
            last_login: 0,
            priv_count: 0,
            privs: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_auth_get(h, name.as_ptr(), &mut out) },
            OK
        );
        assert_eq!(out.id, id);
        assert_eq!(
            unsafe { CStr::from_ptr(out.name) }.to_str().unwrap(),
            "nerzhul"
        );
        assert_eq!(
            unsafe { CStr::from_ptr(out.password) }.to_str().unwrap(),
            "hashed"
        );
        assert_eq!(out.priv_count, 1);
        assert_eq!(
            unsafe { CStr::from_ptr(*out.privs) }.to_str().unwrap(),
            "server"
        );
        unsafe { factory_world_auth_free(&mut out) };
        assert!(out.name.is_null() && out.privs.is_null());
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn player_save_load_free_round_trip() {
        let dir = TempDir::new("player");
        let h = open(&dir);
        let name = CString::new("p").unwrap();
        let item0 = b"default:wood 1".to_vec();
        let item1 = b"default:stone 2".to_vec();
        let slots = [0i32, 3i32];
        let datas = [item0.as_ptr(), item1.as_ptr()];
        let lens = [item0.len(), item1.len()];
        let inv_name = CString::new("main").unwrap();
        let inv = FactoryWorldInventory {
            inv_id: 0,
            width: 4,
            name: inv_name.as_ptr(),
            size: 8,
            item_count: 2,
            item_slots: slots.as_ptr(),
            item_data: datas.as_ptr(),
            item_lens: lens.as_ptr(),
        };
        let mk = CString::new("infamy").unwrap();
        let mv = CString::new("0").unwrap();
        let keys = [mk.as_ptr()];
        let vals = [mv.as_ptr()];
        let player = FactoryWorldPlayer {
            name: name.as_ptr(),
            pitch: 0.5,
            yaw: -1.25,
            x: 10.0,
            y: 20.0,
            z: 30.0,
            hp: 17,
            breath: 9,
            inventory_count: 1,
            inventories: &inv,
            meta_count: 1,
            meta_keys: keys.as_ptr(),
            meta_values: vals.as_ptr(),
        };
        assert_eq!(unsafe { factory_world_player_save(h, &player) }, OK);

        let mut out: FactoryWorldLoadedPlayer = FactoryWorldLoadedPlayer {
            pitch: 0.0,
            yaw: 0.0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            hp: 0,
            breath: 0,
            inventory_count: 0,
            inventories: ptr::null_mut(),
            meta_count: 0,
            meta_keys: ptr::null_mut(),
            meta_values: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_player_load(h, name.as_ptr(), &mut out) },
            OK
        );
        assert_eq!(out.hp, 17);
        assert_eq!(out.inventory_count, 1);
        let inv = unsafe { &*out.inventories };
        assert_eq!(inv.item_count, 2);
        assert_eq!(
            unsafe { CStr::from_ptr(inv.name) }.to_str().unwrap(),
            "main"
        );
        let slots = unsafe { std::slice::from_raw_parts(inv.item_slots, 2) };
        let datas = unsafe { std::slice::from_raw_parts(inv.item_data, 2) };
        let lens = unsafe { std::slice::from_raw_parts(inv.item_lens, 2) };
        assert_eq!(slots, &[0, 3]);
        assert_eq!(
            unsafe { std::slice::from_raw_parts(datas[0], lens[0]) },
            &item0[..]
        );
        assert_eq!(
            unsafe { std::slice::from_raw_parts(datas[1], lens[1]) },
            &item1[..]
        );
        assert_eq!(out.meta_count, 1);
        assert_eq!(
            unsafe { CStr::from_ptr(*out.meta_keys) }.to_str().unwrap(),
            "infamy"
        );
        unsafe { factory_world_player_load_free(&mut out) };
        assert!(out.inventories.is_null() && out.meta_keys.is_null());
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn modstorage_and_string_lists() {
        let dir = TempDir::new("mod");
        let h = open(&dir);
        let modname = CString::new("alpha").unwrap();
        let key = b"k1".to_vec();
        let value = b"v1".to_vec();
        assert_eq!(
            unsafe {
                factory_world_modstorage_set(
                    h,
                    modname.as_ptr(),
                    key.as_ptr(),
                    key.len(),
                    value.as_ptr(),
                    value.len(),
                )
            },
            OK
        );
        let mut out: FactoryWorldStringList = FactoryWorldStringList {
            count: 0,
            items: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_modstorage_list_mods(h, &mut out) },
            OK
        );
        assert_eq!(out.count, 1);
        assert_eq!(
            unsafe { CStr::from_ptr(*out.items) }.to_str().unwrap(),
            "alpha"
        );
        unsafe { factory_world_string_list_free(&mut out) };
        assert!(out.items.is_null());
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn modstorage_bulk_reads_round_trip() {
        let dir = TempDir::new("modbulk");
        let h = open(&dir);
        let modname = CString::new("alpha").unwrap();
        let k1 = b"k1".to_vec();
        let v1 = b"v1".to_vec();
        // A key with a NUL byte + high bytes: must survive as a BLOB.
        let k2 = b"a\x00\xff".to_vec();
        let v2 = b"v2".to_vec();
        assert_eq!(
            unsafe {
                factory_world_modstorage_set(
                    h,
                    modname.as_ptr(),
                    k1.as_ptr(),
                    k1.len(),
                    v1.as_ptr(),
                    v1.len(),
                )
            },
            OK
        );
        assert_eq!(
            unsafe {
                factory_world_modstorage_set(
                    h,
                    modname.as_ptr(),
                    k2.as_ptr(),
                    k2.len(),
                    v2.as_ptr(),
                    v2.len(),
                )
            },
            OK
        );

        let mut entries: FactoryWorldModEntryList = FactoryWorldModEntryList {
            count: 0,
            entries: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_modstorage_get_entries(h, modname.as_ptr(), &mut entries) },
            OK
        );
        assert_eq!(entries.count, 2);
        let mut got: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
        for i in 0..entries.count as usize {
            let e = unsafe { &*entries.entries.add(i) };
            let k = unsafe { std::slice::from_raw_parts(e.key.data, e.key.len) }.to_vec();
            let v = unsafe { std::slice::from_raw_parts(e.value.data, e.value.len) }.to_vec();
            got.push((k, v));
        }
        got.sort();
        let mut want = vec![(k1.clone(), v1.clone()), (k2.clone(), v2.clone())];
        want.sort();
        assert_eq!(got, want);
        unsafe { factory_world_modstorage_free_entries(&mut entries) };
        assert!(entries.entries.is_null());

        let mut keys: FactoryWorldBlobList = FactoryWorldBlobList {
            count: 0,
            items: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_modstorage_get_keys(h, modname.as_ptr(), &mut keys) },
            OK
        );
        assert_eq!(keys.count, 2);
        let mut gk: Vec<Vec<u8>> = Vec::new();
        for i in 0..keys.count as usize {
            let b = unsafe { &*keys.items.add(i) };
            gk.push(unsafe { std::slice::from_raw_parts(b.data, b.len) }.to_vec());
        }
        gk.sort();
        let mut wk = vec![k1.clone(), k2.clone()];
        wk.sort();
        assert_eq!(gk, wk);
        unsafe { factory_world_modstorage_free_keys(&mut keys) };
        assert!(keys.items.is_null());
        unsafe { factory_world_destroy(h) };
    }
}
