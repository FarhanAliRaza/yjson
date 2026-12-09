//! `yjson_rs`: the Rust port of the yjson serializer, in progress.
//!
//! The module has one function, `dumps(obj)`, for the default options. See
//! `ser.rs` for what the port covers.
#![allow(static_mut_refs)]
#![allow(clippy::missing_safety_doc)]

use core::ffi::c_int;
use core::mem::MaybeUninit;
use core::ptr::{addr_of_mut, null_mut};
use pyo3_ffi as ffi;

/// Every offset of `src/layout_probe.c`. The port reads a part of them so far.
#[allow(dead_code)]
mod layout {
    include!(concat!(env!("OUT_DIR"), "/layout.rs"));
}
mod float;
mod float_tables;
mod ser;

use ser::{Buf, Ctx};

/// The generation word, then 512 slots of three words. See `Ctx::kc`.
static mut KEY_CACHE: [usize; 1 + 512 * 3] = [0; 1 + 512 * 3];
static mut CTX: MaybeUninit<Ctx> = MaybeUninit::uninit();

unsafe extern "C" fn dumps(
    _module: *mut ffi::PyObject,
    args: *const *mut ffi::PyObject,
    nargs: ffi::Py_ssize_t,
    kwnames: *mut ffi::PyObject,
) -> *mut ffi::PyObject {
    if ffi::PyVectorcall_NARGS(nargs as usize) != 1 || (!kwnames.is_null() && ffi::PyTuple_GET_SIZE(kwnames) != 0) {
        ffi::PyErr_SetString(ffi::PyExc_TypeError, c"yjson_rs.dumps() takes one argument for now".as_ptr());
        return null_mut();
    }
    let mut ctx = *CTX.as_ptr();
    // Not zeroed: each container writes its own slot before a reader can see it.
    let mut ancestors = MaybeUninit::<[usize; 257]>::uninit();
    ctx.ancestors = ancestors.as_mut_ptr() as usize;
    // A new generation for each call makes the key cache of the last call stale.
    let generation = addr_of_mut!(KEY_CACHE) as *mut usize;
    *generation += 1;
    let mut buffer = Buf::new(256);
    let ok = ser::ser_value(&mut buffer, &ctx, *args as usize, 0);
    *generation += 1;
    if !ok {
        let code = buffer.err;
        buffer.discard();
        ser::raise(code);
        return null_mut();
    }
    buffer.finish()
}

static mut METHODS: [ffi::PyMethodDef; 2] = [
    ffi::PyMethodDef {
        ml_name: c"dumps".as_ptr(),
        ml_meth: ffi::PyMethodDefPointer { PyCFunctionFastWithKeywords: dumps },
        ml_flags: ffi::METH_FASTCALL | ffi::METH_KEYWORDS,
        ml_doc: c"dumps(obj, /) -> bytes\n\nSerialize obj to compact UTF-8 JSON.".as_ptr(),
    },
    ffi::PyMethodDef::zeroed(),
];

static mut MODULE: ffi::PyModuleDef = ffi::PyModuleDef {
    m_base: ffi::PyModuleDef_HEAD_INIT,
    m_name: c"yjson_rs".as_ptr(),
    m_doc: c"Rust port of the yjson serializer (in progress).".as_ptr(),
    m_size: -1,
    m_methods: addr_of_mut!(METHODS).cast(),
    m_slots: null_mut(),
    m_traverse: None,
    m_clear: None,
    m_free: None,
};

#[no_mangle]
pub unsafe extern "C" fn PyInit_yjson_rs() -> *mut ffi::PyObject {
    let ctx = Ctx {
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
    };
    if !ser::layout_matches(&ctx) {
        if ffi::PyErr_Occurred().is_null() {
            ffi::PyErr_SetString(
                ffi::PyExc_ImportError,
                c"yjson_rs was built for a different CPython object layout".as_ptr(),
            );
        }
        return null_mut();
    }
    CTX.write(ctx);
    let module = ffi::PyModule_Create(addr_of_mut!(MODULE));
    if module.is_null() {
        return null_mut();
    }
    let added: c_int = ffi::PyModule_AddStringConstant(module, c"__version__".as_ptr(), c"0.0.0".as_ptr());
    if added != 0 {
        ffi::Py_DecRef(module);
        return null_mut();
    }
    module
}
