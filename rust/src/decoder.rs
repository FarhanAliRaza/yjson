//! The parser of `loads`. Not ported yet: these entry points refuse each call.
//!
//! `../../src/decoder_api.c` calls them. See `src/decoder.mojo` for the contract.

use core::ffi::c_char;
use pyo3_ffi as ffi;

#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_init(_py_true: isize, _py_false: isize, _py_none: isize) -> isize {
    1
}

#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_destroy(_context: isize) {}

unsafe fn refuse(err_out: isize) -> isize {
    let out = err_out as *mut isize;
    *out = 0;
    *out.add(1) = 0;
    ffi::PyErr_SetString(ffi::PyExc_NotImplementedError, c"loads is not ported to Rust yet".as_ptr() as *const c_char);
    0
}

#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_loads(_context: isize, _data: isize, _length: isize, err_out: isize) -> isize {
    refuse(err_out)
}

#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_loads_typed(
    _context: isize,
    _data: isize,
    _length: isize,
    _plan: isize,
    err_out: isize,
) -> isize {
    refuse(err_out)
}
