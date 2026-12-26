// Main crate entry point. All extern "C" live here or in modules referenced
// here.

mod command;
mod content;
mod ffi;
mod nodes;
mod sim;
mod types;
mod ui;
// Engine world persistence (plan 13): the unified Rust SQLite storage engine
// replacing the C++ Database backends. The module is under construction -- the
// FFI surface (increment 1b) is landed + tested, but a few items are still
// test-only helpers or await the increment-1d consumer rewire (e.g. the
// ModStorage bulk reads), so dead-code is allowed at the module boundary until
// then. The allow is removed once 1d consumes the full surface.
#[allow(dead_code)]
mod world_storage;

pub use ffi::*;
