//! yjson: the serializer and the parser, called by the C code of `../src`.
//!
//! `python_api.c` and `decoder_api.c` own the Python binding: argument
//! parsing, callbacks, errors and the typed-decoding plans. This crate has the
//! loops: `yjson_encode` for `dumps` and `dumps_socket`, and the
//! `yjson_mojo_*` entry points for `loads`.
#![allow(clippy::missing_safety_doc, clippy::too_many_arguments, clippy::needless_range_loop)]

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
// Generated tables: their layout stays as generated.
#[allow(dead_code)]
#[rustfmt::skip]
mod float_tables;
mod ser;

use ser::{put_byte, ser_configured, ser_value, Buf, Ctx};

// The option bits that select a writer. The values are orjson's.
const OPT_INDENT_2: usize = 1;
const OPT_NON_STR_KEYS: usize = 4;
const OPT_SORT_KEYS: usize = 32;
const OPT_APPEND_NEWLINE: usize = 1024;
/// OPT_STRICT_INTEGER and OPT_PASSTHROUGH_SUBCLASS use the generic walker.
const CONFIGURED: usize = 64 | 256;
/// `dumps_socket` sets this bit.
const SOCKET: usize = 65536;

extern "C" {
    fn yjson_check_runtime() -> c_int;
    fn yjson_null() -> *mut ffi::PyObject;
    fn yjson_install(module: usize, context: usize) -> c_int;
    fn yjson_error(code: c_int);
    fn yjson_special_types(which: c_int) -> usize;
}

/// The generation word, then 512 slots of three words. See `Ctx::kc`.
static mut KEY_CACHE: [usize; 1 + 512 * 3] = [0; 1 + 512 * 3];
static mut CTX: MaybeUninit<Ctx> = MaybeUninit::uninit();

/// Serializes `obj` for the C `dumps` and `dumps_socket`. Returns a new bytes
/// object, or 0 with the Python error set.
#[no_mangle]
pub unsafe extern "C" fn yjson_encode(context: usize, obj: usize, request: usize, option: c_long) -> usize {
    let mut ctx = *(context as *const Ctx);
    ctx.request = request;
    // Not zeroed but for slot 0: each container writes its slot before a reader can see it.
    let mut ancestors = MaybeUninit::<[usize; 257]>::uninit();
    ctx.ancestors = ancestors.as_mut_ptr() as usize;
    *(ctx.ancestors as *mut usize) = 0;
    // A new generation for each call makes the key cache of the last call stale.
    let generation = ctx.kc as *mut usize;
    *generation += 1;
    let mut buffer = Buf::new(256);
    let option = option as usize;
    ctx.option = option;
    let b = &mut buffer;
    let c = &ctx;
    let indent = option & OPT_INDENT_2 != 0;
    let sort = option & OPT_SORT_KEYS != 0;
    let nonstr = option & OPT_NON_STR_KEYS != 0;
    let ok = if option & (OPT_INDENT_2 | OPT_NON_STR_KEYS | OPT_SORT_KEYS | CONFIGURED | SOCKET) == 0 {
        ser_value::<false, false, false, false>(b, c, obj, 0)
    } else if option & SOCKET != 0 {
        ser_value::<true, false, true, false>(b, c, obj, 0)
    } else if option & CONFIGURED == 0 {
        // NON_STR_KEYS, SORT_KEYS and INDENT_2 all run on the compact writers.
        match (nonstr, sort, indent) {
            (true, true, true) => ser_value::<true, true, false, true>(b, c, obj, 0),
            (false, true, true) => ser_value::<false, true, false, true>(b, c, obj, 0),
            (true, false, true) => ser_value::<true, false, false, true>(b, c, obj, 0),
            (false, false, true) => ser_value::<false, false, false, true>(b, c, obj, 0),
            (true, true, false) => ser_value::<true, true, false, false>(b, c, obj, 0),
            (false, true, false) => ser_value::<false, true, false, false>(b, c, obj, 0),
            (true, false, false) => ser_value::<true, false, false, false>(b, c, obj, 0),
            (false, false, false) => ser_value::<false, false, false, false>(b, c, obj, 0),
        }
    } else {
        // STRICT_INTEGER and PASSTHROUGH_SUBCLASS: the generic walker.
        match (indent, sort) {
            (true, true) => ser_configured::<true, true, false>(b, c, obj, 0),
            (true, false) => ser_configured::<true, false, false>(b, c, obj, 0),
            (false, true) => ser_configured::<false, true, false>(b, c, obj, 0),
            (false, false) => ser_configured::<false, false, false>(b, c, obj, 0),
        }
    };
    *generation += 1;
    if !ok {
        let code = buffer.err;
        buffer.discard();
        yjson_error(code as c_int);
        return 0;
    }
    if option & OPT_APPEND_NEWLINE != 0 {
        put_byte(&mut buffer, b'\n');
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
        request: 0,
        ancestors: 0,
        option: 0,
        t_datetime: 0,
        t_date: 0,
        t_time: 0,
        utc_addr: 0,
        t_uuid: 0,
        uuid_int_off: 0,
        conv_off: 0,
    });
    if yjson_install(module as usize, context as usize) != 0 {
        ffi::Py_DecRef(module);
        return yjson_null();
    }
    // After `yjson_install`: the C code has the datetime C API and the uuid module.
    (*context).t_datetime = yjson_special_types(0);
    (*context).t_date = yjson_special_types(1);
    (*context).t_time = yjson_special_types(2);
    (*context).utc_addr = yjson_special_types(3);
    (*context).t_uuid = yjson_special_types(4);
    (*context).uuid_int_off = yjson_special_types(5);
    (*context).conv_off = yjson_special_types(6);
    module
}
