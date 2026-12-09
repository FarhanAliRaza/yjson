//! yjson: the serializer and the parser, called by the C code of `../src`.
//!
//! `python_api.c` and `decoder_api.c` own the Python binding: argument
//! parsing, callbacks, errors and the typed-decoding plans. This crate has the
//! loops: `yjson_encode` for `dumps` and `dumps_socket`, and the
//! `yjson_mojo_*` entry points for `loads`.
#![allow(clippy::missing_safety_doc)]

use core::ffi::{c_int, c_long};
use core::mem::MaybeUninit;
use core::ptr::{addr_of_mut, null_mut};
use pyo3_ffi as ffi;

/// Every offset of `src/layout_probe.c`.
#[allow(dead_code)]
mod layout {
    include!(concat!(env!("OUT_DIR"), "/layout.rs"));
}
mod decoder;
mod float;
mod float_tables;
mod ser;

use ser::{Buf, Ctx};

extern "C" {
    fn yjson_check_runtime() -> c_int;
    fn yjson_null() -> *mut ffi::PyObject;
    fn yjson_install(module: usize, context: usize) -> c_int;
    fn yjson_error(code: c_int);
}

/// The generation word, then 512 slots of three words. See `Ctx::kc`.
static mut KEY_CACHE: [usize; 1 + 512 * 3] = [0; 1 + 512 * 3];
static mut CTX: MaybeUninit<Ctx> = MaybeUninit::uninit();

/// Serializes `obj` for the C `dumps`. Returns a new bytes object, or 0 with
/// the Python error set.
#[no_mangle]
pub unsafe extern "C" fn yjson_encode(context: usize, obj: usize, _request: usize, option: c_long) -> usize {
    let mut ctx = *(context as *const Ctx);
    // Not zeroed: each container writes its own slot before a reader can see it.
    let mut ancestors = MaybeUninit::<[usize; 257]>::uninit();
    ctx.ancestors = ancestors.as_mut_ptr() as usize;
    // A new generation for each call makes the key cache of the last call stale.
    let generation = ctx.kc as *mut usize;
    *generation += 1;
    let mut buffer = Buf::new(256);
    let ok = option == 0 && ser::ser_value(&mut buffer, &ctx, obj, 0);
    *generation += 1;
    if !ok {
        let code = buffer.err;
        buffer.discard();
        yjson_error(code as c_int);
        return 0;
    }
    buffer.finish() as usize
}

static mut MODULE: ffi::PyModuleDef = ffi::PyModuleDef {
    m_base: ffi::PyModuleDef_HEAD_INIT,
    m_name: c"yjson".as_ptr(),
    m_doc: core::ptr::null(),
    m_size: -1,
    m_methods: null_mut(),
    m_slots: null_mut(),
    m_traverse: None,
    m_clear: None,
    m_free: None,
};

#[no_mangle]
pub unsafe extern "C" fn PyInit_yjson() -> *mut ffi::PyObject {
    if yjson_check_runtime() == 0 {
        return yjson_null();
    }
    let module = ffi::PyModule_Create(addr_of_mut!(MODULE));
    if module.is_null() {
        return yjson_null();
    }
    // The context and the key cache live for the life of the process: the
    // module is never unloaded.
    let context = addr_of_mut!(CTX) as *mut Ctx;
    context.write(Ctx {
        t_str: addr_of_mut!(ffi::PyUnicode_Type) as usize,
        t_int: addr_of_mut!(ffi::PyLong_Type) as usize,
        t_float: addr_of_mut!(ffi::PyFloat_Type) as usize,
        t_list: addr_of_mut!(ffi::PyList_Type) as usize,
        t_dict: addr_of_mut!(ffi::PyDict_Type) as usize,
        t_bool: addr_of_mut!(ffi::PyBool_Type) as usize,
        t_tuple: addr_of_mut!(ffi::PyTuple_Type) as usize,
        none_addr: ffi::Py_None() as usize,
        true_addr: ffi::Py_True() as usize,
        kc: addr_of_mut!(KEY_CACHE) as usize,
        ancestors: 0,
    });
    if yjson_install(module as usize, context as usize) != 0 {
        ffi::Py_DecRef(module);
        return yjson_null();
    }
    module
}
