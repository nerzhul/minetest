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
//   -2 = absent. No panic escapes: every entry wraps its body in
//   `catch_unwind` and falls back to 2 (null / no-op for non-status returns)
//   if the body panics.

use super::{
    auth::AuthEntry,
    players::{InventoryLoad, InventorySave, PlayerLoadData, PlayerSaveData},
    WorldStorage,
};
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

/// `from_raw_parts` requires a non-null pointer even when `len == 0`, so a
/// null/empty caller buffer must not be passed through: map it to the shared
/// empty slice instead. Callers still reject null with `len > 0` upstream.
unsafe fn slice_or_empty<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(ptr, len)
    }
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !handle.is_null() {
            drop(Box::from_raw(handle));
        }
    }));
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
    catch_unwind(AssertUnwindSafe(|| {
        let Some(h) = handle.as_ref() else {
            return ERR_INVALID;
        };
        // Serialize the single sqlite connection (rusqlite's Connection is
        // !Sync — concurrent borrows panic): the server thread and the Emerge
        // threads both call these entries.
        let _storage_guard = super::storage_lock();
        if data.is_null() && len > 0 {
            return ERR_INVALID;
        }
        let data = slice_or_empty(data, len);
        match h.storage.save_block(x, y, z, data) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// Two-pass list into caller-allocated parallel i16 arrays.
///
/// Returns the written count (>= 0) on success, a NEGATIVE code on error —
/// a count is never negative, so errors can never be mistaken for a count
/// (the status codes OK/ERR_* of the other entries would collide with
/// small counts). `out_count` (the total, for the two-pass protocol) is
/// zeroed before any fallible work: a panic or a DB error leaves the
/// caller with an empty list, never a stale count.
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
    if !out_count.is_null() {
        *out_count = 0;
    }
    catch_unwind(AssertUnwindSafe(|| {
        let Some(h) = handle.as_ref() else {
            return -1;
        };
        // Serialize the single sqlite connection (rusqlite's Connection is
        // !Sync — concurrent borrows panic): the server thread and the Emerge
        // threads both call these entries.
        let _storage_guard = super::storage_lock();
        let blocks = match h.storage.list_blocks() {
            Ok(b) => b,
            Err(_) => return -1,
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
    }))
    .unwrap_or(-1)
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
    catch_unwind(AssertUnwindSafe(|| {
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
        let key = slice_or_empty(key, key_len);
        let value = slice_or_empty(value, value_len);
        match h.storage.set_mod_entry(&modname, key, value) {
            Ok(()) => OK,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
        let key = slice_or_empty(key, key_len);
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
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
        let key = slice_or_empty(key, key_len);
        match h.storage.has_mod_entry(&modname, key) {
            Ok(true) => OK,
            Ok(false) => ABSENT,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
        let key = slice_or_empty(key, key_len);
        match h.storage.remove_mod_entry(&modname, key) {
            Ok(true) => OK,
            Ok(false) => ABSENT,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
}

/// # Safety
/// `handle` valid; `modname` NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_remove_mod(
    handle: *mut WorldHandle,
    modname: *const c_char,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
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
/// empty) on interior NUL or allocation failure; the partial fill is freed
/// before returning.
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
    if arr.is_null() {
        return false;
    }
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
    let _ = catch_unwind(AssertUnwindSafe(|| {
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
    }));
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_list_mods(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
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
    if arr.is_null() {
        return false;
    }
    for i in 0..count {
        ptr::write(
            arr.add(i),
            FactoryWorldBlob {
                data: ptr::null_mut(),
                len: 0,
            },
        );
    }
    // Publish before filling so a partial fill is released by `free_blob_list`
    // on the error path below (null data slots are skipped there).
    o.count = count as u32;
    o.items = arr;
    for (i, b) in blobs.iter().enumerate() {
        let blob = &mut *arr.add(i);
        blob.data = alloc_bytes(b);
        blob.len = b.len();
        if blob.data.is_null() && !b.is_empty() {
            free_blob_list(out);
            return false;
        }
    }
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
    catch_unwind(AssertUnwindSafe(|| {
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
                if arr.is_null() {
                    return ERR_INVALID;
                }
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
                // Publish before filling so a partial fill is released by
                // `factory_world_modstorage_free_entries` on the error path.
                o.count = count as u32;
                o.entries = arr;
                for (i, (k, v)) in entries.iter().enumerate() {
                    let e = &mut *arr.add(i);
                    e.key = FactoryWorldBlob {
                        data: alloc_bytes(k),
                        len: k.len(),
                    };
                    e.value = FactoryWorldBlob {
                        data: alloc_bytes(v),
                        len: v.len(),
                    };
                    if (e.key.data.is_null() && !k.is_empty())
                        || (e.value.data.is_null() && !v.is_empty())
                    {
                        factory_world_modstorage_free_entries(out);
                        return ERR_INVALID;
                    }
                }
                OK
            }
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
}

/// Free a `FactoryWorldModEntryList` from `factory_world_modstorage_get_entries`.
///
/// # Safety
/// `list` was returned by `factory_world_modstorage_get_entries` and not freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_free_entries(
    list: *mut FactoryWorldModEntryList,
) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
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
    }));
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// Free a `FactoryWorldBlobList` from `factory_world_modstorage_get_keys`.
///
/// # Safety
/// `list` was returned by `factory_world_modstorage_get_keys` and not freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_modstorage_free_keys(list: *mut FactoryWorldBlobList) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        free_blob_list(list);
    }));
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

/// Fill `tmp` from a database entry. Every allocation is published to `tmp`
/// as soon as it succeeds, so on failure (OOM / interior NUL) the caller
/// releases the partial fill with `factory_world_auth_free(&mut tmp)`; the
/// privs array is pre-nulled and published with its final count before being
/// filled, because the free walks `priv_count` slots and skips null ones.
unsafe fn fill_auth_entry(entry: &AuthEntry, tmp: &mut FactoryWorldAuthEntry) -> bool {
    let Some(name) = alloc_cstring(&entry.name) else {
        return false;
    };
    tmp.name = name;
    let Some(password) = alloc_cstring(&entry.password) else {
        return false;
    };
    tmp.password = password;
    let count = entry.privileges.len();
    if count == 0 {
        return true;
    }
    let Ok(layout) = Layout::array::<*mut c_char>(count) else {
        return false;
    };
    let arr = alloc(layout) as *mut *mut c_char;
    if arr.is_null() {
        return false;
    }
    for i in 0..count {
        *arr.add(i) = ptr::null_mut();
    }
    tmp.privs = arr;
    tmp.priv_count = count as u32;
    for (i, pr) in entry.privileges.iter().enumerate() {
        let Some(p) = alloc_cstring(pr) else {
            return false;
        };
        *arr.add(i) = p;
    }
    true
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
    catch_unwind(AssertUnwindSafe(|| {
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
                // Fill a temporary entry and publish it to `out` only on full
                // success, so every error path releases the partial fill through
                // `factory_world_auth_free(&mut tmp)` instead of leaking it.
                let mut tmp = FactoryWorldAuthEntry {
                    id: entry.id,
                    name: ptr::null_mut(),
                    password: ptr::null_mut(),
                    last_login: entry.last_login,
                    priv_count: 0,
                    privs: ptr::null_mut(),
                };
                if fill_auth_entry(&entry, &mut tmp) {
                    *out = tmp;
                    OK
                } else {
                    factory_world_auth_free(&mut tmp);
                    ERR_INVALID
                }
            }
            Ok(None) => ABSENT,
            Err(_) => ERR_IO,
        }
    }))
    .unwrap_or(ERR_IO)
}

/// Free the Rust-allocated strings/privileges of a `FactoryWorldAuthEntry`.
///
/// # Safety
/// `entry` was returned by `factory_world_auth_get` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_free(entry: *mut FactoryWorldAuthEntry) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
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
    }));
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
    if input.priv_count > 0 {
        // Fail closed: a null array with a non-zero count is a caller bug,
        // not "zero privileges".
        if input.privs.is_null() {
            return None;
        }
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// # Safety
/// `handle` valid; `name` NUL-terminated.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_delete(
    handle: *mut WorldHandle,
    name: *const c_char,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_list_names(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// No-op auth reload for interface parity (the C++ `AuthDatabase::reload` is
/// empty for SQLite).
///
/// # Safety
/// `handle` valid.
#[no_mangle]
pub unsafe extern "C" fn factory_world_auth_reload(handle: *mut WorldHandle) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
        let Some(h) = handle.as_ref() else {
            return ERR_INVALID;
        };
        // Serialize the single sqlite connection (rusqlite's Connection is
        // !Sync — concurrent borrows panic): the server thread and the Emerge
        // threads both call these entries.
        let _storage_guard = super::storage_lock();
        h.storage.reload();
        OK
    }))
    .unwrap_or(ERR_IO)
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
        if p.inventories.is_null() {
            return None;
        }
        let inv_slice = std::slice::from_raw_parts(p.inventories, p.inventory_count as usize);
        for inv in inv_slice {
            let inv_name = if inv.name.is_null() {
                String::new()
            } else {
                c_str(inv.name)?
            };
            let mut items = Vec::with_capacity(inv.item_count as usize);
            if inv.item_count > 0 {
                if inv.item_slots.is_null() || inv.item_data.is_null() || inv.item_lens.is_null() {
                    return None;
                }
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
        if p.meta_keys.is_null() || p.meta_values.is_null() {
            return None;
        }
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// # Safety
/// `handle` valid; `out` writable; caller frees with `factory_world_string_list_free`.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_list(
    handle: *mut WorldHandle,
    out: *mut FactoryWorldStringList,
) -> c_int {
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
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
    // the matching `Layout::from_size_align(len, 1)`. Returns null on OOM,
    // which callers distinguish from the empty-blob null via `bytes.is_empty()`.
    let layout = Layout::from_size_align(bytes.len(), 1).unwrap();
    unsafe {
        let p = alloc(layout);
        if p.is_null() {
            return ptr::null_mut();
        }
        ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        p
    }
}

/// Zero-initialized inventory slot: every pointer null, so the matching free
/// skips whatever has not been allocated yet.
fn empty_loaded_inventory() -> FactoryWorldLoadedInventory {
    FactoryWorldLoadedInventory {
        inv_id: 0,
        width: 0,
        name: ptr::null_mut(),
        size: 0,
        item_count: 0,
        item_slots: ptr::null_mut(),
        item_data: ptr::null_mut(),
        item_lens: ptr::null_mut(),
    }
}

/// Fill one loaded-inventory slot. Each array is fully initialized then
/// published to `slot` immediately, so on failure (OOM / interior NUL)
/// `factory_world_player_load_free` releases the partial fill: the free skips
/// null fields, and a published array is always safe to walk.
unsafe fn fill_loaded_inventory(
    inv: &InventoryLoad,
    slot: &mut FactoryWorldLoadedInventory,
) -> bool {
    slot.inv_id = inv.inv_id;
    slot.width = inv.width;
    slot.size = inv.size;
    let Some(name) = alloc_cstring(&inv.name) else {
        return false;
    };
    slot.name = name;
    let n = inv.items.len();
    slot.item_count = n as u32;
    if n == 0 {
        return true;
    }
    let Ok(slots_layout) = Layout::array::<i32>(n) else {
        return false;
    };
    let slots = alloc(slots_layout) as *mut i32;
    if slots.is_null() {
        return false;
    }
    for (j, (s, _)) in inv.items.iter().enumerate() {
        *slots.add(j) = *s;
    }
    slot.item_slots = slots;
    let Ok(lens_layout) = Layout::array::<usize>(n) else {
        return false;
    };
    let lens = alloc(lens_layout) as *mut usize;
    if lens.is_null() {
        return false;
    }
    for (j, (_, b)) in inv.items.iter().enumerate() {
        *lens.add(j) = b.len();
    }
    slot.item_lens = lens;
    let Ok(data_layout) = Layout::array::<*mut u8>(n) else {
        return false;
    };
    let datas = alloc(data_layout) as *mut *mut u8;
    if datas.is_null() {
        return false;
    }
    for j in 0..n {
        *datas.add(j) = ptr::null_mut();
    }
    slot.item_data = datas;
    for (j, (_, b)) in inv.items.iter().enumerate() {
        let d = alloc_bytes(b);
        if d.is_null() && !b.is_empty() {
            return false;
        }
        *datas.add(j) = d;
    }
    true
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
        let count = data.inventories.len();
        let Ok(layout) = Layout::array::<FactoryWorldLoadedInventory>(count) else {
            return false;
        };
        let invs = alloc(layout) as *mut FactoryWorldLoadedInventory;
        if invs.is_null() {
            return false;
        }
        for i in 0..count {
            ptr::write(invs.add(i), empty_loaded_inventory());
        }
        // Publish before filling so the error paths below release a partial
        // fill through `factory_world_player_load_free(out)`.
        o.inventory_count = count as u32;
        o.inventories = invs;
        for (i, inv) in data.inventories.iter().enumerate() {
            if !fill_loaded_inventory(inv, &mut *invs.add(i)) {
                factory_world_player_load_free(out);
                return false;
            }
        }
    }

    if !data.metadata.is_empty() {
        let m = data.metadata.len();
        let Ok(layout) = Layout::array::<*mut c_char>(m) else {
            factory_world_player_load_free(out);
            return false;
        };
        let keys = alloc(layout) as *mut *mut c_char;
        let values = alloc(layout) as *mut *mut c_char;
        if keys.is_null() || values.is_null() {
            if !keys.is_null() {
                dealloc(keys as *mut u8, layout);
            }
            if !values.is_null() {
                dealloc(values as *mut u8, layout);
            }
            factory_world_player_load_free(out);
            return false;
        }
        for j in 0..m {
            *keys.add(j) = ptr::null_mut();
            *values.add(j) = ptr::null_mut();
        }
        // Publish before filling (same reason as the inventories above): the
        // free walks `meta_count` slots and skips the null ones.
        o.meta_keys = keys;
        o.meta_values = values;
        o.meta_count = m as u32;
        for (j, (k, v)) in data.metadata.iter().enumerate() {
            let Some(kc) = alloc_cstring(k) else {
                factory_world_player_load_free(out);
                return false;
            };
            *keys.add(j) = kc;
            let Some(vc) = alloc_cstring(v) else {
                factory_world_player_load_free(out);
                return false;
            };
            *values.add(j) = vc;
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
    catch_unwind(AssertUnwindSafe(|| {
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
    }))
    .unwrap_or(ERR_IO)
}

/// Free a `FactoryWorldLoadedPlayer` returned by `factory_world_player_load`.
///
/// # Safety
/// `player` was returned by `factory_world_player_load` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn factory_world_player_load_free(player: *mut FactoryWorldLoadedPlayer) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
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
                                                if let Ok(bl) = Layout::from_size_align(lens[j], 1)
                                                {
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
    }));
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
        // Fail-closed error path: a NEGATIVE return (never confusable with
        // a count) and out_count zeroed — no stale count on error.
        let mut stale = 99usize;
        let st = unsafe {
            factory_world_map_list_blocks(
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                &mut stale,
            )
        };
        assert!(st < 0, "error returns must be negative, got {st}");
        assert_eq!(stale, 0, "out_count is zeroed on error");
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

    #[test]
    fn slice_or_empty_never_builds_a_null_slice() {
        // null + 0 must map to the shared empty slice, never to
        // from_raw_parts(null, 0) which is UB even for len == 0.
        assert!(unsafe { slice_or_empty::<u8>(ptr::null(), 0) }.is_empty());
        let b = b"abc";
        assert!(unsafe { slice_or_empty(b.as_ptr(), 0) }.is_empty());
        assert_eq!(unsafe { slice_or_empty(b.as_ptr(), 3) }, b"abc");
    }

    #[test]
    fn map_save_block_accepts_null_with_zero_len() {
        let dir = TempDir::new("mapnull");
        let h = open(&dir);
        // null data with len 0 is a valid empty block, not UB.
        assert_eq!(
            unsafe { factory_world_map_save_block(h, 1, 2, 3, ptr::null(), 0) },
            OK
        );
        // null data with len > 0 is still rejected.
        assert_eq!(
            unsafe { factory_world_map_save_block(h, 1, 2, 3, ptr::null(), 4) },
            ERR_INVALID
        );
        // The empty block round-trips as an empty blob.
        let mut len = 99usize;
        assert_eq!(
            unsafe { factory_world_map_load_block(h, 1, 2, 3, ptr::null_mut(), 0, &mut len) },
            OK
        );
        assert_eq!(len, 0);
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn modstorage_accepts_null_with_zero_len() {
        let dir = TempDir::new("modnull");
        let h = open(&dir);
        let modname = CString::new("alpha").unwrap();
        // Empty key + empty value via null pointers: valid, no UB.
        assert_eq!(
            unsafe {
                factory_world_modstorage_set(h, modname.as_ptr(), ptr::null(), 0, ptr::null(), 0)
            },
            OK
        );
        assert_eq!(
            unsafe { factory_world_modstorage_has(h, modname.as_ptr(), ptr::null(), 0) },
            OK
        );
        let mut len = 99usize;
        assert_eq!(
            unsafe {
                factory_world_modstorage_get(
                    h,
                    modname.as_ptr(),
                    ptr::null(),
                    0,
                    ptr::null_mut(),
                    0,
                    &mut len,
                )
            },
            OK
        );
        assert_eq!(len, 0);
        // null with a non-zero length is still rejected.
        assert_eq!(
            unsafe {
                factory_world_modstorage_set(h, modname.as_ptr(), ptr::null(), 1, ptr::null(), 0)
            },
            ERR_INVALID
        );
        // Bulk reads over the empty blob: null data + len 0 is the convention.
        let mut entries: FactoryWorldModEntryList = FactoryWorldModEntryList {
            count: 0,
            entries: ptr::null_mut(),
        };
        assert_eq!(
            unsafe { factory_world_modstorage_get_entries(h, modname.as_ptr(), &mut entries) },
            OK
        );
        assert_eq!(entries.count, 1);
        let e = unsafe { &*entries.entries };
        assert!(e.key.data.is_null() && e.key.len == 0);
        assert!(e.value.data.is_null() && e.value.len == 0);
        unsafe { factory_world_modstorage_free_entries(&mut entries) };
        assert_eq!(
            unsafe { factory_world_modstorage_remove(h, modname.as_ptr(), ptr::null(), 0) },
            OK
        );
        assert_eq!(
            unsafe { factory_world_modstorage_has(h, modname.as_ptr(), ptr::null(), 0) },
            ABSENT
        );
        unsafe { factory_world_destroy(h) };
    }

    fn empty_player(name: *const c_char) -> FactoryWorldPlayer {
        FactoryWorldPlayer {
            name,
            pitch: 0.0,
            yaw: 0.0,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            hp: 20,
            breath: 10,
            inventory_count: 0,
            inventories: ptr::null(),
            meta_count: 0,
            meta_keys: ptr::null(),
            meta_values: ptr::null(),
        }
    }

    #[test]
    fn player_save_rejects_null_arrays_with_nonzero_counts() {
        let dir = TempDir::new("playernull");
        let h = open(&dir);
        let name = CString::new("p").unwrap();

        // Sanity: zero counts with null arrays is the valid empty player.
        let p = empty_player(name.as_ptr());
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, OK);

        // inventory_count > 0 with null inventories: invalid, no OOB read.
        let mut p = empty_player(name.as_ptr());
        p.inventory_count = 1;
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);

        // meta_count > 0 with null meta_keys / meta_values.
        let mut p = empty_player(name.as_ptr());
        p.meta_count = 1;
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);
        let mk = CString::new("k").unwrap();
        let keys = [mk.as_ptr()];
        let mut p = empty_player(name.as_ptr());
        p.meta_count = 1;
        p.meta_keys = keys.as_ptr();
        p.meta_values = ptr::null();
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);

        // item_count > 0 with null item arrays inside an inventory.
        let inv = FactoryWorldInventory {
            inv_id: 0,
            width: 1,
            name: ptr::null(),
            size: 1,
            item_count: 1,
            item_slots: ptr::null(),
            item_data: ptr::null(),
            item_lens: ptr::null(),
        };
        let mut p = empty_player(name.as_ptr());
        p.inventory_count = 1;
        p.inventories = &inv;
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);

        // Only item_slots null (the other two arrays valid): still invalid.
        let datas: [*const u8; 1] = [b"x".as_ptr()];
        let lens = [1usize];
        let inv = FactoryWorldInventory {
            inv_id: 0,
            width: 1,
            name: ptr::null(),
            size: 1,
            item_count: 1,
            item_slots: ptr::null(),
            item_data: datas.as_ptr(),
            item_lens: lens.as_ptr(),
        };
        let mut p = empty_player(name.as_ptr());
        p.inventory_count = 1;
        p.inventories = &inv;
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);

        // All arrays valid but a null item data pointer: still invalid.
        let slots = [0i32];
        let datas: [*const u8; 1] = [ptr::null()];
        let lens = [0usize];
        let inv = FactoryWorldInventory {
            inv_id: 0,
            width: 1,
            name: ptr::null(),
            size: 1,
            item_count: 1,
            item_slots: slots.as_ptr(),
            item_data: datas.as_ptr(),
            item_lens: lens.as_ptr(),
        };
        let mut p = empty_player(name.as_ptr());
        p.inventory_count = 1;
        p.inventories = &inv;
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, ERR_INVALID);

        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn player_load_empty_inventories_and_meta() {
        let dir = TempDir::new("playerempty");
        let h = open(&dir);
        let name = CString::new("p").unwrap();
        let p = empty_player(name.as_ptr());
        assert_eq!(unsafe { factory_world_player_save(h, &p) }, OK);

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
        assert_eq!(out.hp, 20);
        assert_eq!(out.inventory_count, 0);
        assert!(out.inventories.is_null());
        assert_eq!(out.meta_count, 0);
        assert!(out.meta_keys.is_null() && out.meta_values.is_null());
        unsafe { factory_world_player_load_free(&mut out) };
        unsafe { factory_world_destroy(h) };
    }

    #[test]
    fn auth_input_rejects_null_privs_with_nonzero_count() {
        let dir = TempDir::new("authnull");
        let h = open(&dir);
        let name = CString::new("nerzhul").unwrap();
        let pass = CString::new("hashed").unwrap();

        // priv_count > 0 with privs == null must fail closed, not silently
        // mean "zero privileges".
        let input = FactoryWorldAuthInput {
            name: name.as_ptr(),
            password: pass.as_ptr(),
            last_login: 0,
            priv_count: 1,
            privs: ptr::null(),
        };
        let mut id = 0u64;
        assert_eq!(
            unsafe { factory_world_auth_create(h, &input, &mut id) },
            ERR_INVALID
        );
        assert_eq!(
            unsafe { factory_world_auth_save(h, 1, &input) },
            ERR_INVALID
        );

        // The rejected create must not have persisted anything.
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
            ABSENT
        );

        // priv_count == 0 with null privs remains the valid "no privileges".
        let input = FactoryWorldAuthInput {
            name: name.as_ptr(),
            password: pass.as_ptr(),
            last_login: 0,
            priv_count: 0,
            privs: ptr::null(),
        };
        assert_eq!(unsafe { factory_world_auth_create(h, &input, &mut id) }, OK);
        assert!(id > 0);
        unsafe { factory_world_destroy(h) };
    }
}
