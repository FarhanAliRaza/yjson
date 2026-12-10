//! The writers of `src/yjson.mojo`, ported one for one.
//!
//! A `const` parameter replaces each `comptime` parameter of the Mojo source:
//! `NONSTR` (OPT_NON_STR_KEYS), `SORT` (OPT_SORT_KEYS), `SOCKET`
//! (`dumps_socket`) and `INDENT` (OPT_INDENT_2). The compiler builds one
//! writer for each combination that `yjson_encode` uses.
//!
//! Each function reads CPython objects at the offsets `build.rs` probes. The
//! C code checks them against live objects at import.

use core::ffi::{c_char, c_int, c_long};
use core::mem::MaybeUninit;
use core::ptr::null_mut;
use pyo3_ffi as ffi;

use crate::float::{
    bits_batch4, float16_bits_at, float32_bits_at, float_batch, float_bits_at, float_pair_at, leaf_floats_at, NO_BATCH,
};
use crate::layout::*;

extern "C" {
    /// Not exported by pyo3-ffi. CPython keeps it for extension modules.
    fn _PyBytes_Resize(bytes: *mut *mut ffi::PyObject, size: isize) -> c_int;
    // ../../src/python_api.c: one 2 KB buffer for small results, busy during a call.
    fn yjson_scratch_acquire() -> usize;
    fn yjson_scratch_release();
    // ../../src/python_api.c: the paths that call Python code or raise.
    fn yjson_big_integer(object: usize) -> usize;
    fn yjson_surrogate_string(object: usize) -> usize;
    fn yjson_enter_fallback(request: usize) -> c_int;
    fn yjson_pin_ancestors(request: usize, ancestors: usize, depth: c_long) -> c_int;
    fn yjson_tz_datetime_text(request: usize, object: usize, dst: *mut u8) -> c_int;
    fn yjson_dataclass_plan(object: usize) -> usize;
    fn yjson_unset_attribute(object: usize, key: usize);
    fn yjson_datetime64_text(value: i64, unit: c_int, option: c_long, dst: *mut u8) -> c_int;
    fn yjson_numpy_datetime_array(request: usize, object: usize, info: *mut usize) -> c_int;
    fn yjson_convert(request: usize, object: usize, kind: *mut c_int, ancestors: usize, depth: c_long) -> usize;
    fn yjson_dict_records(
        request: usize,
        object: usize,
        sort: c_int,
        nonstr: c_int,
        storage: usize,
        capacity: c_long,
        ancestors: usize,
        depth: c_long,
    ) -> usize;
    fn yjson_release_records(items: usize, count: c_long, storage: usize);
    fn yjson_strict_integer(object: usize) -> c_int;
}

// The option bits that the writers read. The values are orjson's.
const OPT_NAIVE_UTC: usize = 2;
const OPT_NON_STR_KEYS: usize = 4;
const OPT_OMIT_MICROSECONDS: usize = 8;
const OPT_STRICT_INTEGER: usize = 64;
const OPT_UTC_Z: usize = 128;
const OPT_PASSTHROUGH_SUBCLASS: usize = 256;
const OPT_PASSTHROUGH_DATETIME: usize = 512;
const OPT_PASSTHROUGH_DATACLASS: usize = 2048;

const STR_COMPACT: u32 = 0x20;
const STR_ASCII: u32 = 0x40;
const FLAG_LONG_SUBCLASS: usize = 1 << 24;
const FLAG_LIST_SUBCLASS: usize = 1 << 25;
const FLAG_UNICODE_SUBCLASS: usize = 1 << 28;
const FLAG_DICT_SUBCLASS: usize = 1 << 29;
const SCRATCH_CAP: usize = 2048;
/// `int_fast` returns this for an int that is not compact.
const NOT_FAST: usize = usize::MAX;

pub const ERR_INTEGER_OR_STR: u32 = 2;
pub const ERR_RECURSION: u32 = 3;
pub const ERR_KEY: u32 = 4;
pub const ERR_MUTATED: u32 = 8;

#[cold]
#[inline(never)]
pub(crate) fn cold() {}

#[inline(always)]
fn likely(b: bool) -> bool {
    if !b {
        cold();
    }
    b
}

#[inline(always)]
fn unlikely(b: bool) -> bool {
    if b {
        cold();
    }
    b
}

// ---------------- CPython object layout ----------------

#[inline(always)]
unsafe fn rdb(addr: usize, off: usize) -> usize {
    *((addr + off) as *const usize)
}

#[inline(always)]
pub(crate) unsafe fn rdi(addr: usize, index: usize) -> usize {
    *(addr as *const usize).add(index)
}

#[inline(always)]
pub unsafe fn ob_type(o: usize) -> usize {
    rdb(o, OB_TYPE)
}

/// `ob_size` of a list, tuple or bytes, and `ma_used` of a dict: the same word.
#[inline(always)]
pub unsafe fn ob_size(o: usize) -> usize {
    const { assert!(DICT_USED == OB_SIZE) };
    rdb(o, OB_SIZE)
}

#[inline(always)]
pub unsafe fn list_items(o: usize) -> usize {
    rdb(o, LIST_ITEMS)
}

#[inline(always)]
pub unsafe fn tuple_items(o: usize) -> usize {
    o + TUPLE_ITEMS
}

/// `lv_tag`: `ndigits << 3 | sign` (0 positive, 1 zero, 2 negative). CPython
/// 3.11 keeps a signed digit count in `ob_size`; the same tag is built from it.
#[inline(always)]
pub unsafe fn long_tag(o: usize) -> usize {
    if LONG_TAGGED != 0 {
        rdb(o, LONG_TAG)
    } else {
        let size = rdb(o, LONG_TAG) as isize;
        (size.unsigned_abs() << 3) | usize::from(size == 0) | (usize::from(size < 0) << 1)
    }
}

#[inline(always)]
pub unsafe fn long_digits(o: usize) -> *const u32 {
    (o + LONG_DIGITS) as *const u32
}

#[inline(always)]
pub unsafe fn float_bits(o: usize) -> u64 {
    *((o + FLOAT_VALUE) as *const u64)
}

#[inline(always)]
unsafe fn dict_keys(o: usize) -> usize {
    rdb(o, DICT_KEYS)
}

#[inline(always)]
unsafe fn tp_name(tp: usize) -> *const u8 {
    rdb(tp, TP_NAME) as *const u8
}

#[inline(always)]
unsafe fn bytes_data(o: usize) -> *mut u8 {
    (o + BYTES_DATA) as *mut u8
}

// ---------------- output buffer: writes into a bytes object, no final copy ----------------

pub struct Buf {
    /// The bytes object, or 0 while the scratch buffer holds the output.
    pub obj: usize,
    pub p: *mut u8,
    pub len: usize,
    pub cap: usize,
    pub err: u32,
}

impl Buf {
    #[inline(always)]
    pub unsafe fn new(cap: usize) -> Buf {
        let scratch = yjson_scratch_acquire();
        if scratch != 0 {
            return Buf { obj: 0, p: scratch as *mut u8, len: 0, cap: SCRATCH_CAP, err: 0 };
        }
        let obj = ffi::PyBytes_FromStringAndSize(core::ptr::null(), cap as isize) as usize;
        if obj == 0 {
            std::process::abort();
        }
        Buf { obj, p: bytes_data(obj), len: 0, cap, err: 0 }
    }

    #[inline(always)]
    pub unsafe fn ensure(&mut self, n: usize) {
        if self.len + n > self.cap {
            self.grow(n);
        }
    }

    /// After the small start, the sizes follow orjson's sequence (4063 * 2^k),
    /// so the allocator recycles the buffers the same way.
    #[cold]
    #[inline(never)]
    pub unsafe fn grow(&mut self, n: usize) {
        let mut nc = if self.cap < 4096 - 33 { 4096 - 33 } else { self.cap };
        while nc < self.len + n {
            nc *= 2;
        }
        if self.obj == 0 {
            let no = ffi::PyBytes_FromStringAndSize(core::ptr::null(), nc as isize) as usize;
            if no == 0 {
                std::process::abort();
            }
            let dst = bytes_data(no);
            core::ptr::copy_nonoverlapping(self.p, dst, self.len);
            yjson_scratch_release();
            self.obj = no;
            self.p = dst;
            self.cap = nc;
            return;
        }
        let mut o = self.obj as *mut ffi::PyObject;
        if _PyBytes_Resize(&mut o, nc as isize) != 0 {
            std::process::abort();
        }
        self.obj = o as usize;
        self.p = bytes_data(self.obj);
        self.cap = nc;
    }

    /// The finished bytes object. It consumes the buffer.
    pub unsafe fn finish(self) -> *mut ffi::PyObject {
        if self.obj == 0 {
            let copied = ffi::PyBytes_FromStringAndSize(self.p as *const c_char, self.len as isize);
            yjson_scratch_release();
            return copied;
        }
        if self.cap >= 1 << 20 {
            // A large result keeps its allocation and only gets its size set, as
            // orjson does. A shrink in place leaves glibc a freed chunk below the
            // next peak, and each call then maps fresh pages.
            *((self.obj + OB_SIZE) as *mut usize) = self.len;
            *self.p.add(self.len) = 0;
            return self.obj as *mut ffi::PyObject;
        }
        let mut o = self.obj as *mut ffi::PyObject;
        if _PyBytes_Resize(&mut o, self.len as isize) != 0 {
            return core::ptr::null_mut();
        }
        o
    }

    /// Releases the buffer after a failed call.
    pub unsafe fn discard(self) {
        if self.obj == 0 {
            yjson_scratch_release();
        } else {
            ffi::Py_DecRef(self.obj as *mut ffi::PyObject);
        }
    }
}

/// The exact types and singletons the writers compare against, and the key cache.
#[derive(Clone, Copy)]
pub struct Ctx {
    pub t_str: usize,
    pub t_int: usize,
    pub t_float: usize,
    pub t_list: usize,
    pub t_dict: usize,
    pub t_bool: usize,
    pub t_tuple: usize,
    pub none_addr: usize,
    pub true_addr: usize,
    /// Key cache: a generation word, then 512 slots of {key, offset, generation << 16 | size}.
    pub kc: usize,
    /// The C request of this call: options, `default` and its nesting count.
    pub request: usize,
    /// The containers open at each depth. The C code pins them before a callback.
    pub ancestors: usize,
    pub option: usize,
    // The exact datetime, date and time types, the `datetime.timezone.utc`
    // singleton, `uuid.UUID` and the offset of its `int` slot (0: not readable).
    pub t_datetime: usize,
    pub t_date: usize,
    pub t_time: usize,
    pub utc_addr: usize,
    pub t_uuid: usize,
    pub uuid_int_off: usize,
    /// The offset of the `default` nesting count in the C request.
    pub conv_off: usize,
}

// ---------------- strings: compact-ASCII fast path + SIMD escape scan ----------------

static HEX: [u8; 16] = *b"0123456789abcdef";

/// 1 for each byte that needs an escape: below 32, `"` and `\`.
static ESC: [u8; 256] = {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 32 {
        table[i] = 1;
        i += 1;
    }
    table[34] = 1;
    table[92] = 1;
    table
};

#[inline(always)]
unsafe fn esc_slow(dst: *mut u8, n: usize, c: u8) -> usize {
    *dst.add(n) = b'\\';
    let short = match c {
        b'"' | b'\\' => c,
        10 => b'n',
        13 => b'r',
        9 => b't',
        8 => b'b',
        12 => b'f',
        _ => 0,
    };
    if short != 0 {
        *dst.add(n + 1) = short;
        return n + 2;
    }
    *dst.add(n + 1) = b'u';
    *dst.add(n + 2) = b'0';
    *dst.add(n + 3) = b'0';
    *dst.add(n + 4) = HEX[(c >> 4) as usize];
    *dst.add(n + 5) = HEX[(c & 15) as usize];
    n + 6
}

#[inline(never)]
unsafe fn bytes_slow(s: *const u8, cnt: usize, dst: *mut u8, n0: usize) -> usize {
    let mut n = n0;
    for j in 0..cnt {
        let c = *s.add(j);
        if ESC[c as usize] == 0 {
            *dst.add(n) = c;
            n += 1;
        } else {
            n = esc_slow(dst, n, c);
        }
    }
    n
}

/// The UTF-8 text of a str without a CPython call when possible: compact ASCII
/// data in place, compact non-ASCII through its cached utf8 pointer. A source
/// of 0 means failure, with the Python error set.
#[inline(always)]
unsafe fn str_src(o: usize) -> (usize, usize) {
    let state = *((o + STR_STATE) as *const u32);
    if likely(state & (STR_COMPACT | STR_ASCII) == (STR_COMPACT | STR_ASCII)) {
        return (o + STR_ASCII_DATA, rdb(o, STR_LENGTH));
    }
    if state & STR_COMPACT != 0 {
        let utf8_length = rdb(o, STR_UTF8_LENGTH);
        if utf8_length != 0 {
            return (rdb(o, STR_UTF8), utf8_length);
        }
    }
    let mut size: isize = 0;
    let src = ffi::PyUnicode_AsUTF8AndSize(o as *mut ffi::PyObject, &mut size) as usize;
    (src, size as usize)
}

#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
mod scan {
    use core::arch::x86_64::*;

    /// One bit per byte that needs an escape.
    #[inline(always)]
    unsafe fn esc_mask32(v: __m256i) -> u32 {
        let control = _mm256_cmpeq_epi8(_mm256_min_epu8(v, _mm256_set1_epi8(31)), v);
        let quote = _mm256_cmpeq_epi8(v, _mm256_set1_epi8(34));
        let backslash = _mm256_cmpeq_epi8(v, _mm256_set1_epi8(92));
        _mm256_movemask_epi8(_mm256_or_si256(control, _mm256_or_si256(quote, backslash))) as u32
    }

    /// Writes `"`, the escaped bytes and `"` at `dst + n0`. The caller has
    /// reserved `sz * 6 + 66` bytes. On a hit, `trailing_zeros` gives the
    /// position of the escape, so no byte of the chunk is read again.
    #[inline(always)]
    pub unsafe fn escape_at(dst: *mut u8, n0: usize, src: usize, sz: usize) -> usize {
        let s = src as *const u8;
        let mut n = n0;
        *dst.add(n) = b'"';
        n += 1;
        let mut i = 0;
        while i + 64 <= sz {
            let v0 = _mm256_loadu_si256(s.add(i).cast());
            let v1 = _mm256_loadu_si256(s.add(i + 32).cast());
            _mm256_storeu_si256(dst.add(n).cast(), v0);
            _mm256_storeu_si256(dst.add(n + 32).cast(), v1);
            let m64 = esc_mask32(v0) as u64 | ((esc_mask32(v1) as u64) << 32);
            if super::likely(m64 == 0) {
                n += 64;
                i += 64;
            } else {
                let cn = m64.trailing_zeros() as usize;
                n += cn;
                i += cn;
                n = super::esc_slow(dst, n, *s.add(i));
                i += 1;
            }
        }
        while i + 32 <= sz {
            let v = _mm256_loadu_si256(s.add(i).cast());
            _mm256_storeu_si256(dst.add(n).cast(), v);
            let m = esc_mask32(v);
            if super::likely(m == 0) {
                n += 32;
                i += 32;
            } else {
                let cn = m.trailing_zeros() as usize;
                n += cn;
                i += cn;
                n = super::esc_slow(dst, n, *s.add(i));
                i += 1;
            }
        }
        while i < sz {
            let a = src + i;
            let rem = sz - i;
            // A 32-byte load may read past the string, but not into the next page.
            if super::likely((a & 4095) <= 4096 - 32) {
                let v = _mm256_loadu_si256(s.add(i).cast());
                _mm256_storeu_si256(dst.add(n).cast(), v);
                let m = esc_mask32(v) & ((1u32 << rem) - 1);
                if m == 0 {
                    n += rem;
                    break;
                }
                let cn = m.trailing_zeros() as usize;
                n += cn;
                i += cn;
                n = super::esc_slow(dst, n, *s.add(i));
                i += 1;
            } else {
                n = super::bytes_slow(s.add(i), rem, dst, n);
                break;
            }
        }
        *dst.add(n) = b'"';
        n + 1
    }
}

#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
mod scan {
    /// The scalar scan of a target with no vector path yet.
    #[inline(always)]
    pub unsafe fn escape_at(dst: *mut u8, n0: usize, src: usize, sz: usize) -> usize {
        *dst.add(n0) = b'"';
        let n = super::bytes_slow(src as *const u8, sz, dst, n0 + 1);
        *dst.add(n) = b'"';
        n + 1
    }
}

use scan::escape_at;

/// `dumps_socket` writes a str that has no UTF-8 form with `surrogatepass`.
#[inline(always)]
unsafe fn write_str<const SOCKET: bool>(b: &mut Buf, o: usize) -> bool {
    let (src, sz) = str_src(o);
    if unlikely(src == 0) {
        if SOCKET {
            return write_surrogate_string(b, o);
        }
        return false;
    }
    b.ensure(sz * 6 + 66);
    b.len = escape_at(b.p, b.len, src, sz);
    true
}

// ---------------- integers: two-digit stores straight into the output ----------------

static DIGITS: [u8; 200] = *b"0001020304050607080910111213141516171819\
2021222324252627282930313233343536373839\
4041424344454647484950515253545556575859\
6061626364656667686970717273747576777879\
8081828384858687888990919293949596979899";

#[inline(always)]
unsafe fn put2(dst: *mut u8, pos: usize, r: u32) {
    let pair = (DIGITS.as_ptr().add(2 * r as usize) as *const u16).read_unaligned();
    (dst.add(pos) as *mut u16).write_unaligned(pair);
}

/// itoap's write4, the crate orjson uses.
#[inline(always)]
unsafe fn ia_write4(dst: *mut u8, n: usize, v: u32) -> usize {
    if v < 100 {
        if v < 10 {
            *dst.add(n) = v as u8 + b'0';
            return n + 1;
        }
        put2(dst, n, v);
        return n + 2;
    }
    let n1 = v / 100;
    let n2 = v - n1 * 100;
    if v < 1000 {
        *dst.add(n) = n1 as u8 + b'0';
        put2(dst, n + 1, n2);
        return n + 3;
    }
    put2(dst, n, n1);
    put2(dst, n + 2, n2);
    n + 4
}

/// itoap's write8.
#[inline(always)]
unsafe fn ia_write8(dst: *mut u8, n: usize, v: u32) -> usize {
    if v < 10000 {
        return ia_write4(dst, n, v);
    }
    let n1 = v / 10000;
    let n2 = v - n1 * 10000;
    let l;
    if n1 < 100 {
        if n1 < 10 {
            *dst.add(n) = n1 as u8 + b'0';
            l = 5;
        } else {
            put2(dst, n, n1);
            l = 6;
        }
    } else {
        let n11 = n1 / 100;
        let n12 = n1 - n11 * 100;
        if n1 < 1000 {
            *dst.add(n) = n11 as u8 + b'0';
            put2(dst, n + 1, n12);
            l = 7;
        } else {
            put2(dst, n, n11);
            put2(dst, n + 2, n12);
            l = 8;
        }
    }
    let n21 = n2 / 100;
    let n22 = n2 - n21 * 100;
    put2(dst, n + l - 4, n21);
    put2(dst, n + l - 2, n22);
    n + l
}

#[inline(always)]
unsafe fn table_write8(dst: *mut u8, n: usize, val: u32) -> usize {
    let aabb = ((val as u64 * 109951163) >> 40) as u32;
    let ccdd = val - aabb * 10000;
    let aa = (aabb * 5243) >> 19;
    let cc = (ccdd * 5243) >> 19;
    let bb = aabb - aa * 100;
    let dd = ccdd - cc * 100;
    put2(dst, n, aa);
    put2(dst, n + 2, bb);
    put2(dst, n + 4, cc);
    put2(dst, n + 6, dd);
    n + 8
}

#[inline(always)]
unsafe fn table_write4(dst: *mut u8, n: usize, val: u32) -> usize {
    let aa = (val * 5243) >> 19;
    let bb = val - aa * 100;
    put2(dst, n, aa);
    put2(dst, n + 2, bb);
    n + 4
}

/// Writes `v` in decimal at `dst + n` and returns the new end. Out of line: the
/// container loops reach it through `int_fast`, and its table writers would
/// grow those loops. yyjson's split: the high part through the branchy small
/// writer, the low 8 digits through two-digit table stores.
#[inline(never)]
pub(crate) unsafe fn put_u64(dst: *mut u8, n: usize, v: u64) -> usize {
    if v < 100_000_000 {
        return ia_write8(dst, n, v as u32);
    }
    if v < 10_000_000_000_000_000 {
        let hi = v / 100_000_000;
        let lo = (v - hi * 100_000_000) as u32;
        let m = ia_write8(dst, n, hi as u32);
        return table_write8(dst, m, lo);
    }
    let tmp = v / 100_000_000;
    let lo = (v - tmp * 100_000_000) as u32;
    let hi = (tmp / 10000) as u32;
    let mid = (tmp - hi as u64 * 10000) as u32;
    let m = ia_write8(dst, n, hi);
    let m = table_write4(dst, m, mid);
    table_write8(dst, m, lo)
}

/// Returns the new length, or `NOT_FAST` for an int that is not compact (below 2**30).
#[inline(always)]
unsafe fn int_fast(dst: *mut u8, n: usize, o: usize) -> usize {
    let tag = long_tag(o);
    if unlikely(tag >= 16) {
        return NOT_FAST;
    }
    let mag = *long_digits(o) as u64;
    let mut m = n;
    if unlikely(tag & 3 == 2) {
        *dst.add(n) = b'-';
        m = n + 1;
    }
    if likely(mag < 100_000_000) {
        return ia_write8(dst, m, mag as u32);
    }
    put_u64(dst, m, mag)
}

#[inline(never)]
unsafe fn write_surrogate_string(b: &mut Buf, o: usize) -> bool {
    let encoded = yjson_surrogate_string(o);
    if encoded == 0 {
        return false;
    }
    let size = ob_size(encoded);
    b.ensure(size);
    core::ptr::copy_nonoverlapping(bytes_data(encoded), b.p.add(b.len), size);
    b.len += size;
    ffi::Py_DecRef(encoded as *mut ffi::PyObject);
    true
}

/// `dumps_socket` writes an int of any size. CPython makes the decimal text.
#[inline(never)]
unsafe fn write_big_integer(b: &mut Buf, o: usize) -> bool {
    let text = yjson_big_integer(o);
    if text == 0 {
        return false;
    }
    let (src, size) = str_src(text);
    b.ensure(size);
    core::ptr::copy_nonoverlapping(src as *const u8, b.p.add(b.len), size);
    b.len += size;
    ffi::Py_DecRef(text as *mut ffi::PyObject);
    true
}

#[inline(always)]
unsafe fn write_socket_integer(b: &mut Buf, ctx: &Ctx, o: usize, depth: usize) -> bool {
    // CPython can import `_pylong` for a very large int when its digit limit
    // is off. That import can run callbacks, which can release the parents.
    if unlikely((long_tag(o) >> 3) > 6000) && yjson_pin_ancestors(ctx.request, ctx.ancestors, depth as c_long) == 0 {
        return false;
    }
    write_int::<true>(b, o)
}

#[inline(always)]
unsafe fn write_int<const SOCKET: bool>(b: &mut Buf, o: usize) -> bool {
    let tag = long_tag(o);
    if tag >= 16 {
        return write_long_int::<SOCKET>(b, o, tag);
    }
    let val = (1 - (tag & 3) as i64) * *long_digits(o) as i64;
    b.ensure(40);
    let mut n = b.len;
    if val < 0 {
        *b.p.add(n) = b'-';
        n = put_u64(b.p, n + 1, val.unsigned_abs());
    } else {
        n = put_u64(b.p, n, val as u64);
    }
    b.len = n;
    true
}

/// An int that does not fit in 64 bits.
#[inline(always)]
unsafe fn too_wide<const SOCKET: bool>(b: &mut Buf, o: usize) -> bool {
    if SOCKET {
        return write_big_integer(b, o);
    }
    b.err = ERR_INTEGER_OR_STR;
    false
}

/// CPython stores the magnitude in little-endian base-2^30 digits.
#[inline(never)]
unsafe fn write_long_int<const SOCKET: bool>(b: &mut Buf, o: usize, tag: usize) -> bool {
    let count = tag >> 3;
    if unlikely(count > 3) {
        return too_wide::<SOCKET>(b, o);
    }
    let digits = long_digits(o);
    let mut magnitude = *digits as u64 | ((*digits.add(1) as u64) << 30);
    if count == 3 {
        let high = *digits.add(2);
        if unlikely(high >= 16) {
            return too_wide::<SOCKET>(b, o);
        }
        magnitude |= (high as u64) << 60;
    }
    let negative = tag & 3 == 2;
    if unlikely(negative && magnitude > 1u64 << 63) {
        return too_wide::<SOCKET>(b, o);
    }
    b.ensure(40);
    if negative {
        *b.p.add(b.len) = b'-';
        b.len += 1;
    }
    b.len = put_u64(b.p, b.len, magnitude);
    true
}

// ---------------- numeric batches ----------------

/// The digits of four values below 10**8. Returns the 8 ASCII digits of each
/// value (first digit in the low byte), the same words without their leading
/// zeros, and the digit counts. This is Zmij's BCD conversion in 16-bit lanes.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
#[inline(always)]
unsafe fn digits_x4(values: &[u64; 4]) -> ([u64; 4], [u64; 4], [u64; 4]) {
    use core::arch::x86_64::*;
    let x = _mm256_loadu_si256(values.as_ptr().cast());
    let q = _mm256_srli_epi64(_mm256_mul_epu32(x, _mm256_set1_epi64x(109951163)), 40);
    let y = _mm256_add_epi64(x, _mm256_mul_epu32(q, _mm256_set1_epi64x(4294957296)));
    let h = _mm256_mulhi_epu16(y, _mm256_set1_epi32(5243));
    let z = _mm256_add_epi32(y, _mm256_mullo_epi32(_mm256_srli_epi32(h, 3), _mm256_set1_epi32(65436)));
    let q10 = _mm256_mulhi_epu16(z, _mm256_set1_epi16(6554));
    let b = _mm256_add_epi16(z, _mm256_mullo_epi16(q10, _mm256_set1_epi16(246)));
    #[rustfmt::skip]
    let swap = _mm256_setr_epi8(
        7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8,
        7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8,
    );
    let full = _mm256_or_si256(_mm256_shuffle_epi8(b, swap), _mm256_set1_epi8(48));
    let mut count = _mm256_set1_epi64x(1);
    let mut limit = 9i64;
    while limit < 100_000_000 {
        count = _mm256_sub_epi64(count, _mm256_cmpgt_epi64(x, _mm256_set1_epi64x(limit)));
        limit = limit * 10 + 9;
    }
    let shift = _mm256_slli_epi64(_mm256_sub_epi64(_mm256_set1_epi64x(8), count), 3);
    let short = _mm256_srlv_epi64(full, shift);
    let mut out = ([0u64; 4], [0u64; 4], [0u64; 4]);
    _mm256_storeu_si256(out.0.as_mut_ptr().cast(), full);
    _mm256_storeu_si256(out.1.as_mut_ptr().cast(), short);
    _mm256_storeu_si256(out.2.as_mut_ptr().cast(), count);
    out
}

/// The scalar form of a target with no vector path yet.
#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
#[inline(always)]
unsafe fn digits_x4(values: &[u64; 4]) -> ([u64; 4], [u64; 4], [u64; 4]) {
    use crate::float::{eight_digits, ndigits};
    let mut out = ([0u64; 4], [0u64; 4], [0u64; 4]);
    for (lane, &value) in values.iter().enumerate() {
        let count = ndigits(value) as u64;
        let full = eight_digits(value);
        out.0[lane] = full;
        out.1[lane] = full >> ((8 - count) * 8);
        out.2[lane] = count;
    }
    out
}

#[inline(always)]
unsafe fn prefetch(address: usize) {
    #[cfg(target_arch = "x86_64")]
    core::arch::x86_64::_mm_prefetch::<{ core::arch::x86_64::_MM_HINT_T0 }>(address as *const i8);
    #[cfg(not(target_arch = "x86_64"))]
    let _ = address;
}

/// Four compact ints (below 10**8) of a list as one group. Returns the new
/// length, or `NO_BATCH` when one of the four is not such an int.
#[inline(never)]
unsafe fn int_batch(p: *mut u8, len0: usize, items: usize, i: usize, cnt: usize, t_int: usize) -> usize {
    let mut len = len0;
    let objs = [rdi(items, i), rdi(items, i + 1), rdi(items, i + 2), rdi(items, i + 3)];
    let mut ok = true;
    for &obj in &objs {
        ok &= ob_type(obj) == t_int;
    }
    if !ok {
        return NO_BATCH;
    }
    let mut lane_tags = [0usize; 4];
    let mut tags = 0;
    for lane in 0..4 {
        lane_tags[lane] = long_tag(objs[lane]);
        tags |= lane_tags[lane];
    }
    // All compact: at most one digit (bit 3) and the sign in bits 0-1 (0
    // positive, 1 zero, 2 negative). Bit 2 marks an immortal small int on
    // 3.14+. The sign has no branch, so random signs do not mispredict.
    if tags & !15 != 0 {
        return NO_BATCH;
    }
    if i + 8 <= cnt {
        for lane in 0..4 {
            prefetch(rdi(items, i + 4 + lane));
        }
    }
    let mut m = [0u64; 4];
    for lane in 0..4 {
        m[lane] = *long_digits(objs[lane]) as u64;
    }
    if m[0].max(m[1]).max(m[2]).max(m[3]) >= 100_000_000 {
        return NO_BATCH;
    }
    let (_, words, counts) = digits_x4(&m);
    if tags & 2 == 0 {
        // No negative in this group: nothing between the comma and the digits.
        for lane in 0..4 {
            if i + lane > 0 {
                *p.add(len) = b',';
                len += 1;
            }
            store8(p, len, words[lane]);
            len += counts[lane] as usize;
        }
        return len;
    }
    for lane in 0..4 {
        if i + lane > 0 {
            *p.add(len) = b',';
            len += 1;
        }
        *p.add(len) = b'-';
        len += (lane_tags[lane] >> 1) & 1;
        store8(p, len, words[lane]);
        len += counts[lane] as usize;
    }
    len
}

// ---------------- floats ----------------

#[inline(always)]
unsafe fn float_at(dst: *mut u8, o: usize) -> usize {
    float_bits_at(dst, float_bits(o))
}

#[inline(always)]
unsafe fn write_float(b: &mut Buf, o: usize) {
    b.ensure(96);
    b.len += float_at(b.p.add(b.len), o);
}

// ---------------- stdlib types written from their object layout ----------------

/// The 16 lowercase hex digits of `v`, most significant first.
#[inline(always)]
fn hex16(v: u64) -> [u8; 16] {
    let mut out = [0u8; 16];
    let bytes = v.to_be_bytes();
    for i in 0..8 {
        out[2 * i] = HEX[(bytes[i] >> 4) as usize];
        out[2 * i + 1] = HEX[(bytes[i] & 15) as usize];
    }
    out
}

/// "HH:MM:SS[.ffffff]" at `p + n0` from the packed fields `d`: hour, minute,
/// second, then the microseconds in three bytes.
#[inline(always)]
unsafe fn time_fields_at(p: *mut u8, n0: usize, d: *const u8, option: usize) -> usize {
    let mut n = n0;
    put2(p, n, *d as u32);
    *p.add(n + 2) = b':';
    put2(p, n + 3, *d.add(1) as u32);
    *p.add(n + 5) = b':';
    put2(p, n + 6, *d.add(2) as u32);
    n += 8;
    let us = ((*d.add(3) as u32) << 16) | ((*d.add(4) as u32) << 8) | *d.add(5) as u32;
    if us != 0 && option & OPT_OMIT_MICROSECONDS == 0 {
        *p.add(n) = b'.';
        put2(p, n + 1, us / 10000);
        put2(p, n + 3, (us / 100) % 100);
        put2(p, n + 5, us % 100);
        n += 7;
    }
    n
}

#[inline(always)]
unsafe fn date_fields_at(p: *mut u8, n: usize, d: *const u8) -> usize {
    let year = ((*d as u32) << 8) | *d.add(1) as u32;
    put2(p, n, year / 100);
    put2(p, n + 2, year % 100);
    *p.add(n + 4) = b'-';
    put2(p, n + 5, *d.add(2) as u32);
    *p.add(n + 7) = b'-';
    put2(p, n + 8, *d.add(3) as u32);
    n + 10
}

/// The exact datetime, date and time types, `uuid.UUID` and, with `SUBCLASS`,
/// list and dict subclasses. The fields come from the objects: no Python call.
/// Returns 1 written, 0 not written here (the fallback gets it), -1 error. The
/// C code makes the text of a datetime with a zone that is not
/// `datetime.timezone.utc`.
#[inline(never)]
unsafe fn ser_special<
    const NONSTR: bool,
    const SORT: bool,
    const SOCKET: bool,
    const INDENT: bool,
    const SUBCLASS: bool,
>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> i32 {
    let t = ob_type(o);
    let option = ctx.option;
    if SUBCLASS && !SOCKET && option & OPT_PASSTHROUGH_SUBCLASS == 0 {
        // A list or dict subclass has the layout of its base, so the base
        // writers apply, as in orjson. `ser_value` took the int and str subclasses.
        let flags = rdb(t, TP_FLAGS);
        if flags & FLAG_LIST_SUBCLASS != 0 {
            return if ser_list::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, depth + 1, true) { 1 } else { -1 };
        }
        if flags & FLAG_DICT_SUBCLASS != 0 {
            let ok = if (NONSTR || SORT) && dict_has_general_keys(o) {
                ser_dict_records::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, depth + 1)
            } else if SORT {
                ser_dict_records::<NONSTR, true, SOCKET, INDENT>(b, ctx, o, depth + 1)
            } else {
                ser_dict_items::<NONSTR, false, SOCKET, false, INDENT, false>(b, ctx, o, depth + 1, 0)
            };
            return if ok { 1 } else { -1 };
        }
    }
    if t == ctx.t_datetime {
        if option & OPT_PASSTHROUGH_DATETIME != 0 {
            return 0;
        }
        let mut tz = 0;
        if *((o + DT_HASTZ) as *const u8) != 0 {
            tz = rdb(o, DT_TZINFO);
        }
        if tz != 0 && tz != ctx.utc_addr && tz != ctx.none_addr {
            // The zone is Python code. It can release the containers: pin them.
            if yjson_pin_ancestors(ctx.request, ctx.ancestors, depth as c_long) == 0 {
                return -1;
            }
            b.ensure(48);
            let size = yjson_tz_datetime_text(ctx.request, o, b.p.add(b.len));
            if size < 0 {
                return -1;
            }
            b.len += size as usize;
            return 1;
        }
        b.ensure(48);
        let p = b.p.add(b.len);
        let d = (o + DT_DATA) as *const u8;
        *p = b'"';
        let mut n = date_fields_at(p, 1, d);
        *p.add(n) = b'T';
        n = time_fields_at(p, n + 1, d.add(4), option);
        if tz == ctx.utc_addr || option & OPT_NAIVE_UTC != 0 {
            if option & OPT_UTC_Z != 0 {
                *p.add(n) = b'Z';
                n += 1;
            } else {
                store8(p, n, 0x3030_3A30_302B); // "+00:00"
                n += 6;
            }
        }
        *p.add(n) = b'"';
        b.len += n + 1;
        return 1;
    }
    if t == ctx.t_date {
        if option & OPT_PASSTHROUGH_DATETIME != 0 {
            return 0;
        }
        b.ensure(16);
        let p = b.p.add(b.len);
        *p = b'"';
        let n = date_fields_at(p, 1, (o + DATE_DATA) as *const u8);
        *p.add(n) = b'"';
        b.len += n + 1;
        return 1;
    }
    if t == ctx.t_time {
        // The fallback raises the error of a time with a zone.
        if option & OPT_PASSTHROUGH_DATETIME != 0 || *((o + TIME_HASTZ) as *const u8) != 0 {
            return 0;
        }
        b.ensure(24);
        let p = b.p.add(b.len);
        *p = b'"';
        let n = time_fields_at(p, 1, (o + TIME_DATA) as *const u8, option);
        *p.add(n) = b'"';
        b.len += n + 1;
        return 1;
    }
    if !SOCKET && t == ctx.t_uuid && ctx.uuid_int_off != 0 {
        let v = rdb(o, ctx.uuid_int_off);
        if v == 0 || ob_type(v) != ctx.t_int {
            return 0;
        }
        let tag = long_tag(v);
        let nd = tag >> 3;
        if tag & 3 == 2 || nd > 5 {
            return 0;
        }
        let digits = long_digits(v);
        let mut w = [0u64; 5];
        for (i, word) in w.iter_mut().enumerate().take(nd) {
            *word = *digits.add(i) as u64;
        }
        if w[4] >= 256 {
            return 0;
        }
        let lo = w[0] | (w[1] << 30) | (w[2] << 60);
        let hi = (w[2] >> 4) | (w[3] << 26) | (w[4] << 56);
        b.ensure(64);
        let p = b.p.add(b.len);
        let high = hex16(hi);
        let low = hex16(lo);
        // 8-4-4-4-12: each store overlaps the hyphen written after it.
        (p.add(1) as *mut [u8; 16]).write_unaligned(high);
        core::ptr::copy_nonoverlapping(high.as_ptr().add(8), p.add(10), 8);
        core::ptr::copy_nonoverlapping(high.as_ptr().add(12), p.add(15), 4);
        (p.add(21) as *mut [u8; 16]).write_unaligned(low);
        core::ptr::copy_nonoverlapping(low.as_ptr(), p.add(20), 4);
        *p = b'"';
        *p.add(9) = b'-';
        *p.add(14) = b'-';
        *p.add(19) = b'-';
        *p.add(24) = b'-';
        *p.add(37) = b'"';
        b.len += 38;
        return 1;
    }
    0
}

// ---------------- dispatch: scalars inline, recursion only for containers ----------------

#[inline(always)]
pub unsafe fn put_byte(b: &mut Buf, c: u8) {
    b.ensure(1);
    *b.p.add(b.len) = c;
    b.len += 1;
}

#[inline(always)]
unsafe fn lit4(b: &mut Buf, text: &[u8; 4]) {
    b.ensure(5);
    (b.p.add(b.len) as *mut [u8; 4]).write_unaligned(*text);
    b.len += 4;
}

#[inline(always)]
unsafe fn store8(p: *mut u8, pos: usize, v: u64) {
    (p.add(pos) as *mut u64).write_unaligned(v);
}

const NULL_WORD: u64 = 0x6C6C756E;
const TRUE_WORD: u64 = 0x65757274;
const FALSE_WORD: u64 = 0x65736C6166;

/// `dk_kind == DICT_KEYS_GENERAL` (0). A unicode table and a split table hold
/// only keys of the exact type str.
#[inline(always)]
unsafe fn dict_has_general_keys(o: usize) -> bool {
    *(dict_keys(o) as *const u8).add(DK_KIND) == 0
}

/// Insertion-ordered walk of a unicode-keyed combined table (16-byte entries
/// {key, value}): `PyDict_Next` without the call. An entry with a NULL value is
/// a deleted slot. A general table (it once had a key that is not a str) and a
/// split table (`ma_values` set) use `PyDict_Next`.
struct DictWalk {
    cursor: usize,
    end: usize,
}

impl DictWalk {
    #[inline(always)]
    unsafe fn new(o: usize, keys: usize) -> DictWalk {
        let header = keys as *const u8;
        if rdb(o, DICT_VALUES) == 0 && *header.add(DK_KIND) != 0 {
            let cursor = keys + DK_INDICES + (1usize << *header.add(DK_LOG2_INDEX_BYTES));
            DictWalk { cursor, end: cursor + rdb(keys, DK_NENTRIES) * 16 }
        } else {
            DictWalk { cursor: 0, end: 0 }
        }
    }

    /// The address of the next live entry (key at +0, value at +8), or 0 at the end.
    #[inline(always)]
    unsafe fn next(&mut self) -> usize {
        while self.cursor < self.end {
            let entry = self.cursor;
            self.cursor += 16;
            if rdb(entry, 8) != 0 {
                return entry;
            }
        }
        0
    }
}

/// OPT_INDENT_2 in the compact writers: an optional `,`, then a newline and
/// `2 * depth` spaces at `p + n`. The caller has at least `2 * depth + 34`
/// bytes of slack: the loops keep 160, and `ser_value` sends depth 60 and
/// deeper to the generic walker.
#[inline(always)]
unsafe fn indent_at(p: *mut u8, n: usize, depth: usize, comma: bool) -> usize {
    let mut m = n;
    if comma {
        *p.add(m) = b',';
        m += 1;
    }
    *p.add(m) = b'\n';
    m += 1;
    let spaces = 2 * depth;
    let mut w = 0;
    while w < spaces {
        (p.add(m + w) as *mut [u8; 32]).write_unaligned([b' '; 32]);
        w += 32;
    }
    m + spaces
}

#[inline(always)]
unsafe fn close_indent(b: &mut Buf, depth: usize) {
    b.ensure(2 * depth + 40);
    b.len = indent_at(b.p, b.len, depth, false);
}

/// A dataclass instance, from the plan that the C code builds once for each
/// type: the instance dict in its order without the `_` attributes, or the
/// declared fields read from their slots. No temporary dict and no Python
/// call for each field, and the field names hit the key cache.
#[inline(never)]
unsafe fn ser_dataclass<const NONSTR: bool, const SORT: bool, const SOCKET: bool, const INDENT: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    plan: usize,
    depth: usize,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    if rdb(plan, 8) == 1 {
        let d = ffi::PyObject_GenericGetDict(o as *mut ffi::PyObject, null_mut()) as usize;
        if unlikely(d == 0) {
            ffi::PyErr_Clear();
            return ser_fallback::<NONSTR, SORT, SOCKET, INDENT, false>(b, ctx, o, depth - 1);
        }
        let ok = ser_dict_items::<NONSTR, SORT, SOCKET, false, INDENT, true>(b, ctx, d, depth, 0);
        ffi::Py_DecRef(d as *mut ffi::PyObject);
        return ok;
    }
    // A callback deeper in the tree can run Python code: pin this instance
    // with the containers. A getter can drop the last reference to it: own one.
    *(ctx.ancestors as *mut usize).add(depth) = o;
    ffi::Py_IncRef(o as *mut ffi::PyObject);
    let ok = ser_dataclass_fields::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, plan, depth);
    ffi::Py_DecRef(o as *mut ffi::PyObject);
    ok
}

#[inline(always)]
unsafe fn ser_dataclass_fields<const NONSTR: bool, const SORT: bool, const SOCKET: bool, const INDENT: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    plan: usize,
    depth: usize,
) -> bool {
    let count = rdb(plan, 16);
    let keys = rdb(plan, 24);
    let offsets = rdb(plan, 32);
    put_byte(b, b'{');
    for i in 0..count {
        let k = rdi(keys, i);
        let off = rdi(offsets, i) as isize;
        let v;
        if likely(off >= 0) {
            v = rdb(o, off as usize);
            if unlikely(v == 0) {
                yjson_unset_attribute(o, k);
                return false;
            }
            ffi::Py_IncRef(v as *mut ffi::PyObject);
        } else {
            // The getter is Python code. It can release the containers: pin them.
            if yjson_pin_ancestors(ctx.request, ctx.ancestors, depth as c_long) == 0 {
                return false;
            }
            v = ffi::PyObject_GetAttr(o as *mut ffi::PyObject, k as *mut ffi::PyObject) as usize;
            if v == 0 {
                return false;
            }
        }
        if INDENT {
            indent_sep(b, depth, i > 0);
        } else if i > 0 {
            put_byte(b, b',');
        }
        if !write_cached_key(b, ctx, k) {
            ffi::Py_DecRef(v as *mut ffi::PyObject);
            return false;
        }
        put_byte(b, b':');
        if INDENT {
            put_byte(b, b' ');
        }
        let ok = ser_value::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, v, depth);
        ffi::Py_DecRef(v as *mut ffi::PyObject);
        if !ok {
            return false;
        }
    }
    if INDENT && count > 0 {
        close_indent(b, depth - 1);
    }
    put_byte(b, b'}');
    true
}

/// Containers first: the list and dict loops write str, int, float, None, bool
/// and empty containers themselves, so this dispatch runs mostly for nested
/// containers and uncommon types.
#[inline(always)]
pub unsafe fn ser_value<const NONSTR: bool, const SORT: bool, const SOCKET: bool, const INDENT: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    let t = ob_type(o);
    // The indented writers take `2 * depth` bytes for each separator from the
    // fixed slack of the loops. Very deep nesting uses the generic walker.
    if INDENT && unlikely(depth >= 60) && (t == ctx.t_dict || t == ctx.t_list || t == ctx.t_tuple) {
        return ser_configured::<true, SORT, SOCKET>(b, ctx, o, depth);
    }
    if t == ctx.t_dict {
        if (NONSTR || SORT) && dict_has_general_keys(o) {
            return ser_dict_records::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, depth + 1);
        }
        if SORT {
            return ser_dict_records::<NONSTR, true, SOCKET, INDENT>(b, ctx, o, depth + 1);
        }
        return ser_dict_items::<NONSTR, false, SOCKET, false, INDENT, false>(b, ctx, o, depth + 1, 0);
    }
    if t == ctx.t_list || t == ctx.t_tuple {
        return ser_list::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, depth + 1, t == ctx.t_list);
    }
    if t == ctx.t_str {
        return write_str::<SOCKET>(b, o);
    }
    if t == ctx.t_int {
        if SOCKET {
            return write_socket_integer(b, ctx, o, depth);
        }
        return write_int::<false>(b, o);
    }
    if t == ctx.t_float {
        write_float(b, o);
        return true;
    }
    if o == ctx.none_addr {
        lit4(b, b"null");
        return true;
    }
    if t == ctx.t_bool {
        if o == ctx.true_addr {
            lit4(b, b"true");
        } else {
            lit4(b, b"fals");
            put_byte(b, b'e');
        }
        return true;
    }
    // int and str subclasses (IntEnum, StrEnum, ...) have the layout of the base
    // type: they are written here, as orjson writes them. `dumps_socket` has
    // its own rules.
    if !SOCKET && ctx.option & OPT_PASSTHROUGH_SUBCLASS == 0 {
        let flags = rdb(t, TP_FLAGS);
        if flags & FLAG_LONG_SUBCLASS != 0 {
            return write_int::<false>(b, o);
        }
        if flags & FLAG_UNICODE_SUBCLASS != 0 {
            return write_str::<false>(b, o);
        }
    }
    let special = ser_special::<NONSTR, SORT, SOCKET, INDENT, true>(b, ctx, o, depth);
    if special != 0 {
        return special > 0;
    }
    if is_numpy_type(t) {
        return ser_numpy::<NONSTR, SORT, SOCKET, INDENT, false>(b, ctx, o, depth);
    }
    ser_fallback::<NONSTR, SORT, SOCKET, INDENT, false>(b, ctx, o, depth)
}

// ---------------- NumPy: scalars and arrays from the raw buffer ----------------

#[inline(always)]
unsafe fn is_numpy_type(tp: usize) -> bool {
    let name = tp_name(tp);
    for (i, &c) in b"numpy.".iter().enumerate() {
        if *name.add(i) != c {
            return false;
        }
    }
    true
}

/// Exactly `numpy.ndarray`: a subclass goes to `default`, as in orjson. Only
/// called after `is_numpy_type`, so the name has "numpy." before its NUL.
#[inline(always)]
unsafe fn is_ndarray_type(tp: usize) -> bool {
    let name = tp_name(tp);
    for (i, &c) in b"ndarray\0".iter().enumerate() {
        if *name.add(6 + i) != c {
            return false;
        }
    }
    true
}

// The element kinds of the raw-buffer writers.
const K_F64: i32 = 0;
const K_F32: i32 = 1;
const K_I64: i32 = 2;
const K_I32: i32 = 3;
const K_BOOL: i32 = 4;
const K_U8: i32 = 5;
const K_F16: i32 = 6;
const K_I16: i32 = 7;
const K_I8: i32 = 8;
const K_U16: i32 = 9;
const K_U32: i32 = 10;
const K_U64: i32 = 11;
/// int64 values. `aux` is `option << 8 | unit`. The C code makes the text.
const K_DT64: i32 = 12;

/// The element kind of a single-item buffer format in native byte order:
/// -1 not supported, -2 a byte order that is not native.
#[inline(always)]
unsafe fn buf_kind(fmt: *const u8, isz: usize) -> i32 {
    let mut f = fmt;
    let mut c = *f;
    if c == b'<' || c == b'=' || c == b'@' {
        f = f.add(1);
        c = *f;
    } else if c == b'>' || c == b'!' {
        return -2;
    }
    if *f.add(1) != 0 {
        return -1;
    }
    match (isz, c) {
        (8, b'd') => K_F64,
        (8, b'l' | b'q' | b'n') => K_I64,
        (8, b'L' | b'Q' | b'N') => K_U64,
        (4, b'f') => K_F32,
        (4, b'i' | b'l') => K_I32,
        (4, b'I' | b'L') => K_U32,
        (2, b'e') => K_F16,
        (2, b'h') => K_I16,
        (2, b'H') => K_U16,
        (1, b'?') => K_BOOL,
        (1, b'B') => K_U8,
        (1, b'b') => K_I8,
        _ => -1,
    }
}

/// Writes element `e` of a C-contiguous buffer. Returns the new length, or
/// `NO_BATCH` after a datetime64 value that the C code refused (the Python
/// error is set). The kind is a parameter, so a row loop has no dispatch for
/// each element.
#[inline(always)]
unsafe fn write_elem_k<const KIND: i32>(dst: *mut u8, n: usize, data: usize, e: usize, aux: usize) -> usize {
    match KIND {
        K_F64 => n + float_bits_at(dst.add(n), ((data + e * 8) as *const u64).read_unaligned()),
        K_F32 => n + float32_bits_at(dst.add(n), ((data + e * 4) as *const u32).read_unaligned()),
        K_F16 => n + float16_bits_at(dst.add(n), ((data + e * 2) as *const u16).read_unaligned()),
        K_U64 => put_u64(dst, n, ((data + e * 8) as *const u64).read_unaligned()),
        K_DT64 => {
            let value = ((data + e * 8) as *const i64).read_unaligned();
            let size = yjson_datetime64_text(value, (aux & 0xFF) as c_int, (aux >> 8) as c_long, dst.add(n));
            if size < 0 {
                NO_BATCH
            } else {
                n + size as usize
            }
        }
        K_BOOL => {
            if *((data + e) as *const u8) != 0 {
                store8(dst, n, TRUE_WORD);
                n + 4
            } else {
                store8(dst, n, FALSE_WORD);
                n + 5
            }
        }
        _ => {
            let v: i64 = match KIND {
                K_I64 => ((data + e * 8) as *const i64).read_unaligned(),
                K_I32 => ((data + e * 4) as *const i32).read_unaligned() as i64,
                K_U32 => ((data + e * 4) as *const u32).read_unaligned() as i64,
                K_I16 => ((data + e * 2) as *const i16).read_unaligned() as i64,
                K_U16 => ((data + e * 2) as *const u16).read_unaligned() as i64,
                K_I8 => *((data + e) as *const i8) as i64,
                _ => *((data + e) as *const u8) as i64,
            };
            if v < 0 {
                *dst.add(n) = b'-';
                put_u64(dst, n + 1, v.unsigned_abs())
            } else {
                put_u64(dst, n, v as u64)
            }
        }
    }
}

/// The form with a runtime kind, for one scalar and for the indented writer.
#[inline(always)]
unsafe fn write_elem(dst: *mut u8, n: usize, data: usize, e: usize, kind: i32, aux: usize) -> usize {
    match kind {
        K_F64 => write_elem_k::<K_F64>(dst, n, data, e, aux),
        K_I64 => write_elem_k::<K_I64>(dst, n, data, e, aux),
        K_I32 => write_elem_k::<K_I32>(dst, n, data, e, aux),
        K_BOOL => write_elem_k::<K_BOOL>(dst, n, data, e, aux),
        K_F32 => write_elem_k::<K_F32>(dst, n, data, e, aux),
        K_U8 => write_elem_k::<K_U8>(dst, n, data, e, aux),
        K_F16 => write_elem_k::<K_F16>(dst, n, data, e, aux),
        K_I16 => write_elem_k::<K_I16>(dst, n, data, e, aux),
        K_I8 => write_elem_k::<K_I8>(dst, n, data, e, aux),
        K_U16 => write_elem_k::<K_U16>(dst, n, data, e, aux),
        K_U32 => write_elem_k::<K_U32>(dst, n, data, e, aux),
        K_U64 => write_elem_k::<K_U64>(dst, n, data, e, aux),
        _ => write_elem_k::<K_DT64>(dst, n, data, e, aux),
    }
}

/// Elements `j0..chunk` of one row, with commas. The row starts at index
/// `first` of the dimension. Returns the new length, or `NO_BATCH` on error.
#[inline(always)]
unsafe fn row_tail<const KIND: i32>(
    p: *mut u8,
    len0: usize,
    data: usize,
    base: usize,
    first: usize,
    j0: usize,
    chunk: usize,
    aux: usize,
) -> usize {
    let mut len = len0;
    for j in j0..chunk {
        if first + j > 0 {
            *p.add(len) = b',';
            len += 1;
        }
        len = write_elem_k::<KIND>(p, len, data, base + j, aux);
        if KIND == K_DT64 && unlikely(len == NO_BATCH) {
            return NO_BATCH;
        }
    }
    len
}

/// The output bytes reserved for each element, with its separator.
#[inline(always)]
fn elem_reserve(kind: i32) -> usize {
    if kind == K_DT64 {
        40
    } else if kind <= K_F32 {
        26
    } else {
        22
    }
}

/// The row writer of the kinds with no batch. Returns `NO_BATCH` on error.
#[inline(never)]
unsafe fn row_other(
    kind: i32,
    p: *mut u8,
    len: usize,
    data: usize,
    base: usize,
    first: usize,
    j: usize,
    chunk: usize,
    aux: usize,
) -> usize {
    match kind {
        K_F32 => row_tail::<K_F32>(p, len, data, base, first, j, chunk, aux),
        K_U8 => row_tail::<K_U8>(p, len, data, base, first, j, chunk, aux),
        K_F16 => row_tail::<K_F16>(p, len, data, base, first, j, chunk, aux),
        K_I16 => row_tail::<K_I16>(p, len, data, base, first, j, chunk, aux),
        K_I8 => row_tail::<K_I8>(p, len, data, base, first, j, chunk, aux),
        K_U16 => row_tail::<K_U16>(p, len, data, base, first, j, chunk, aux),
        K_U32 => row_tail::<K_U32>(p, len, data, base, first, j, chunk, aux),
        K_U64 => row_tail::<K_U64>(p, len, data, base, first, j, chunk, aux),
        K_BOOL => row_tail::<K_BOOL>(p, len, data, base, first, j, chunk, aux),
        _ => row_tail::<K_DT64>(p, len, data, base, first, j, chunk, aux),
    }
}

/// A C-contiguous N-d array as nested JSON arrays, read from the raw buffer.
/// `KIND >= 0` builds the function for one element kind, and the kind checks
/// fold away. `KIND == -1` is the generic instance for the less common kinds.
#[inline(never)]
unsafe fn nd_rec<const KIND: i32>(
    b: &mut Buf,
    data: usize,
    kind_rt: i32,
    shp: usize,
    ndim: usize,
    dim: usize,
    e0: usize,
    block: usize,
    aux: usize,
) -> bool {
    let kind = if KIND >= 0 { KIND } else { kind_rt };
    let cnt = rdi(shp, dim);
    put_byte(b, b'[');
    if dim == ndim - 1 {
        let mut i = 0;
        while i < cnt {
            let chunk = (cnt - i).min(256);
            b.ensure(chunk * (if kind == K_DT64 { 40 } else { 32 }) + 8);
            let p = b.p;
            let mut len = b.len;
            let mut j = 0;
            if kind == K_F64 {
                while j + 4 <= chunk {
                    let at = (data + (e0 + i + j) * 8) as *const [u64; 4];
                    let bits = at.read_unaligned();
                    let r = bits_batch4(p, len, &bits, i + j == 0);
                    if r != NO_BATCH {
                        len = r;
                    } else {
                        // NaN, Infinity, zero or a subnormal in this group: one
                        // at a time for these four, then the batches continue.
                        for q in 0..4 {
                            if i + j + q > 0 {
                                *p.add(len) = b',';
                                len += 1;
                            }
                            len = write_elem_k::<K_F64>(p, len, data, e0 + i + j + q, 0);
                        }
                    }
                    j += 4;
                }
            }
            if kind == K_I64 || kind == K_I32 {
                // Signed ints, four at a time, |v| < 10**16: two 8-digit words
                // for each lane and a layout with no branch.
                while j + 4 <= chunk {
                    let mut high = [0u64; 4];
                    let mut low = [0u64; 4];
                    let mut negative = [0usize; 4];
                    let mut fits = true;
                    for q in 0..4 {
                        let e = e0 + i + j + q;
                        let v = if kind == K_I64 {
                            ((data + e * 8) as *const i64).read_unaligned()
                        } else {
                            ((data + e * 4) as *const i32).read_unaligned() as i64
                        };
                        negative[q] = usize::from(v < 0);
                        let magnitude = v.unsigned_abs();
                        fits &= magnitude < 10_000_000_000_000_000;
                        let h = magnitude / 100_000_000;
                        high[q] = h;
                        low[q] = magnitude.wrapping_sub(h.wrapping_mul(100_000_000));
                    }
                    if !fits {
                        for q in 0..4 {
                            if i + j + q > 0 {
                                *p.add(len) = b',';
                                len += 1;
                            }
                            len = if kind == K_I64 {
                                write_elem_k::<K_I64>(p, len, data, e0 + i + j + q, 0)
                            } else {
                                write_elem_k::<K_I32>(p, len, data, e0 + i + j + q, 0)
                            };
                        }
                        j += 4;
                        continue;
                    }
                    let (low_full, low_short, low_count) = digits_x4(&low);
                    if high[0] | high[1] | high[2] | high[3] == 0 {
                        // The common case: all four have at most 8 digits.
                        for q in 0..4 {
                            if i + j + q > 0 {
                                *p.add(len) = b',';
                                len += 1;
                            }
                            *p.add(len) = b'-';
                            len += negative[q];
                            store8(p, len, low_short[q]);
                            len += low_count[q] as usize;
                        }
                        j += 4;
                        continue;
                    }
                    let (_, high_short, high_count) = digits_x4(&high);
                    for q in 0..4 {
                        if i + j + q > 0 {
                            *p.add(len) = b',';
                            len += 1;
                        }
                        *p.add(len) = b'-';
                        len += negative[q];
                        let big = high[q] != 0;
                        store8(p, len, if big { high_short[q] } else { low_short[q] });
                        let first_len = (if big { high_count[q] } else { low_count[q] }) as usize;
                        store8(p, len + first_len, low_full[q]);
                        len += first_len + if big { 8 } else { 0 };
                    }
                    j += 4;
                }
            }
            if kind == K_BOOL {
                // Bools: no branch, one 8-byte store for each element.
                while j < chunk {
                    *p.add(len) = b',';
                    len += usize::from(i + j > 0);
                    let truth = usize::from(*((data + e0 + i + j) as *const u8) != 0);
                    store8(p, len, if truth == 1 { TRUE_WORD } else { FALSE_WORD });
                    len += 5 - truth;
                    j += 1;
                }
            }
            let base = e0 + i;
            if kind == K_F64 {
                len = row_tail::<K_F64>(p, len, data, base, i, j, chunk, aux);
            } else if kind == K_I64 {
                len = row_tail::<K_I64>(p, len, data, base, i, j, chunk, aux);
            } else if kind == K_I32 {
                len = row_tail::<K_I32>(p, len, data, base, i, j, chunk, aux);
            } else if kind != K_BOOL {
                // The other kinds stay out of line, so this function stays small.
                len = row_other(kind, p, len, data, base, i, j, chunk, aux);
                if unlikely(len == NO_BATCH) {
                    return false;
                }
            }
            b.len = len;
            i += chunk;
        }
    } else {
        let sub = block.checked_div(cnt).unwrap_or(0);
        for i in 0..cnt {
            if i > 0 {
                put_byte(b, b',');
            }
            if !nd_rec::<KIND>(b, data, kind, shp, ndim, dim + 1, e0 + i * sub, sub, aux) {
                return false;
            }
        }
    }
    put_byte(b, b']');
    true
}

/// The whole array through the instance built for its kind.
#[inline(always)]
unsafe fn nd_write(b: &mut Buf, data: usize, kind: i32, shp: usize, ndim: usize, block: usize, aux: usize) -> bool {
    match kind {
        K_F64 => nd_rec::<K_F64>(b, data, kind, shp, ndim, 0, 0, block, aux),
        K_I64 => nd_rec::<K_I64>(b, data, kind, shp, ndim, 0, 0, block, aux),
        K_I32 => nd_rec::<K_I32>(b, data, kind, shp, ndim, 0, 0, block, aux),
        K_BOOL => nd_rec::<K_BOOL>(b, data, kind, shp, ndim, 0, 0, block, aux),
        _ => nd_rec::<-1>(b, data, kind, shp, ndim, 0, 0, block, aux),
    }
}

/// OPT_INDENT_2: one element on each line, as the indented list writer does.
/// `depth` is the nesting level of the array. Its elements get `2 * depth` spaces.
#[inline(never)]
unsafe fn nd_rec_indent(
    b: &mut Buf,
    data: usize,
    kind: i32,
    shp: usize,
    ndim: usize,
    dim: usize,
    e0: usize,
    block: usize,
    aux: usize,
    depth: usize,
) -> bool {
    let cnt = rdi(shp, dim);
    put_byte(b, b'[');
    if dim == ndim - 1 {
        for i in 0..cnt {
            b.ensure(2 * depth + 96);
            let p = b.p;
            let mut len = indent_at(p, b.len, depth, i > 0);
            len = write_elem(p, len, data, e0 + i, kind, aux);
            if unlikely(len == NO_BATCH) {
                return false;
            }
            b.len = len;
        }
    } else {
        let sub = block.checked_div(cnt).unwrap_or(0);
        for i in 0..cnt {
            b.ensure(2 * depth + 48);
            b.len = indent_at(b.p, b.len, depth, i > 0);
            if !nd_rec_indent(b, data, kind, shp, ndim, dim + 1, e0 + i * sub, sub, aux, depth + 1) {
                return false;
            }
        }
    }
    if cnt > 0 {
        close_indent(b, depth - 1);
    }
    put_byte(b, b']');
    true
}

/// NumPy scalars and arrays. A scalar of a numeric kind gives a 0-d buffer and
/// is written in place. An array goes through the buffer protocol. A
/// datetime64 array gives no buffer, so the C code reads its array interface.
/// The fallback gets all other objects, and the C code applies orjson's rules
/// there: an array that is not contiguous, a 0-d array and a dtype with no
/// support use `default` or raise.
#[inline(never)]
unsafe fn ser_numpy<
    const NONSTR: bool,
    const SORT: bool,
    const SOCKET: bool,
    const INDENT: bool,
    const CONFIG: bool,
>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    let tp = ob_type(o);
    // np.float64 is a float subclass: the memory layout of float.
    if ffi::PyType_IsSubtype(tp as *mut ffi::PyTypeObject, ctx.t_float as *mut ffi::PyTypeObject) != 0 {
        b.ensure(40);
        b.len += float_at(b.p.add(b.len), o);
        return true;
    }
    let is_array = is_ndarray_type(tp);
    let mut view = MaybeUninit::<ffi::Py_buffer>::zeroed();
    let vp = view.as_mut_ptr();
    if ffi::PyObject_GetBuffer(o as *mut ffi::PyObject, vp, 0x1C) == 0 {
        let data = (*vp).buf as usize;
        let total = (*vp).len as usize;
        let isz = (*vp).itemsize as usize;
        let ndim = (*vp).ndim as usize;
        let fmt = (*vp).format as *const u8;
        let shp = (*vp).shape as usize;
        let strd = (*vp).strides as usize;
        let kind = if fmt.is_null() { -1 } else { buf_kind(fmt, isz) };
        if !is_array {
            if kind >= 0 && ndim == 0 {
                b.ensure(48);
                b.len = write_elem(b.p, b.len, data, 0, kind, 0);
                ffi::PyBuffer_Release(vp);
                return true;
            }
        } else {
            let mut contig = kind >= 0 && ndim >= 1 && isz > 0;
            if contig && strd != 0 {
                let mut expect = isz;
                for d in (0..ndim).rev() {
                    if rdi(shp, d) > 1 && rdi(strd, d) != expect {
                        contig = false;
                    }
                    expect = expect.wrapping_mul(rdi(shp, d));
                }
            }
            if contig {
                let ok = if INDENT {
                    nd_rec_indent(b, data, kind, shp, ndim, 0, 0, total / isz, 0, depth + 1)
                } else {
                    // One reservation for the whole array: no repeated grow and copy.
                    b.ensure((total / isz) * elem_reserve(kind) + ndim * 64 + 64);
                    nd_write(b, data, kind, shp, ndim, total / isz, 0)
                };
                ffi::PyBuffer_Release(vp);
                return ok;
            }
        }
        ffi::PyBuffer_Release(vp);
    } else {
        ffi::PyErr_Clear();
        if is_array {
            // info: data, ndim, shape, unit, capsule, element count
            let mut info = [0usize; 8];
            let status = yjson_numpy_datetime_array(ctx.request, o, info.as_mut_ptr());
            if status < 0 {
                return false;
            }
            if status == 1 {
                let aux = (ctx.option << 8) | info[3];
                let ok = if INDENT {
                    nd_rec_indent(b, info[0], K_DT64, info[2], info[1], 0, 0, info[5], aux, depth + 1)
                } else {
                    b.ensure(info[5] * 40 + info[1] * 64 + 64);
                    nd_rec::<-1>(b, info[0], K_DT64, info[2], info[1], 0, 0, info[5], aux)
                };
                ffi::Py_DecRef(info[4] as *mut ffi::PyObject);
                return ok;
            }
        }
    }
    ser_fallback::<NONSTR, SORT, SOCKET, INDENT, CONFIG>(b, ctx, o, depth)
}

// ---------------- lists ----------------

/// A list or tuple that starts with a number. The loop has the numeric
/// batches and no leaf-list path, so it stays small.
#[inline(never)]
unsafe fn ser_list_num<const NONSTR: bool, const SORT: bool, const SOCKET: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
    is_list: bool,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    *(ctx.ancestors as *mut usize).add(depth) = o;
    let t_int = ctx.t_int;
    let t_float = ctx.t_float;
    let t_str = ctx.t_str;
    let none_addr = ctx.none_addr;
    let cnt = ob_size(o);
    let mut items = if is_list { list_items(o) } else { tuple_items(o) };
    put_byte(b, b'[');
    let mut p = b.p;
    let mut len = b.len;
    let mut cap = b.cap;
    let mut i = 0;
    let mut skip_until = 0;
    while i < cnt {
        if unlikely(len + 160 > cap) {
            b.len = len;
            b.grow(160);
            p = b.p;
            cap = b.cap;
        }
        let v = rdi(items, i);
        let t = ob_type(v);
        // The batches are out of line, so this loop stays small. After a
        // failed attempt, the loop does not try a batch for 16 items.
        if i >= skip_until {
            if t == t_int && i + 4 <= cnt {
                let r = int_batch(p, len, items, i, cnt, t_int);
                if r != NO_BATCH {
                    len = r;
                    i += 4;
                    continue;
                }
                skip_until = i + 16;
            } else if t == t_float && i + 4 <= cnt {
                let r = float_batch(p, len, items, i, t_float);
                if r != NO_BATCH {
                    len = r;
                    i += 4;
                    continue;
                }
                skip_until = i + 16;
            }
        }
        if i > 0 {
            *p.add(len) = b',';
            len += 1;
        }
        if t == t_int {
            // One to three CPython digits (up to 64 bits) inline: this loop is
            // numbers only, so its size has no effect on the string paths.
            let tag = long_tag(v);
            if likely(tag < 32) {
                let digits = long_digits(v);
                let mut mag = *digits as u64;
                let mut fits = true;
                if tag >= 16 {
                    mag |= (*digits.add(1) as u64) << 30;
                    if tag >= 24 {
                        let high = *digits.add(2) as u64;
                        mag |= high << 60;
                        fits = high < 16 && !(tag & 3 == 2 && mag > 1u64 << 63);
                    }
                }
                if likely(fits) {
                    let mut m = len;
                    if tag & 3 == 2 {
                        *p.add(len) = b'-';
                        m = len + 1;
                    }
                    len = if mag < 100_000_000 { ia_write8(p, m, mag as u32) } else { put_u64(p, m, mag) };
                    i += 1;
                    continue;
                }
            }
        } else if t == t_float {
            len += float_at(p.add(len), v);
            i += 1;
            continue;
        } else if v == none_addr {
            store8(p, len, NULL_WORD);
            len += 4;
            i += 1;
            continue;
        }
        if t == t_str {
            let (vsrc, vsz) = str_src(v);
            if unlikely(vsrc == 0) {
                b.len = len;
                if SOCKET {
                    if !write_surrogate_string(b, v) {
                        return false;
                    }
                    p = b.p;
                    len = b.len;
                    cap = b.cap;
                    i += 1;
                    continue;
                }
                return false;
            }
            let vneed = vsz * 6 + 66;
            if unlikely(len + vneed > cap) {
                b.len = len;
                b.grow(vneed);
                p = b.p;
                cap = b.cap;
            }
            len = escape_at(p, len, vsrc, vsz);
            i += 1;
            continue;
        }
        b.len = len;
        if !ser_value::<NONSTR, SORT, SOCKET, false>(b, ctx, v, depth) {
            return false;
        }
        if is_list {
            if ob_size(o) != cnt {
                b.err = ERR_MUTATED;
                return false;
            }
            items = list_items(o);
        }
        p = b.p;
        len = b.len;
        cap = b.cap;
        i += 1;
    }
    b.len = len;
    put_byte(b, b']');
    true
}

#[inline(never)]
unsafe fn ser_list<const NONSTR: bool, const SORT: bool, const SOCKET: bool, const INDENT: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
    is_list: bool,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    *(ctx.ancestors as *mut usize).add(depth) = o;
    let t_int = ctx.t_int;
    let t_float = ctx.t_float;
    let t_str = ctx.t_str;
    let none_addr = ctx.none_addr;
    let t_dict = ctx.t_dict;
    let t_list = ctx.t_list;
    let cnt = ob_size(o);
    let mut items = if is_list { list_items(o) } else { tuple_items(o) };
    if !INDENT && cnt >= 8 {
        let t0 = ob_type(rdi(items, 0));
        if t0 == ctx.t_int || t0 == ctx.t_float {
            return ser_list_num::<NONSTR, SORT, SOCKET>(b, ctx, o, depth, is_list);
        }
    }
    put_byte(b, b'[');
    let mut p = b.p;
    let mut len = b.len;
    let mut cap = b.cap;
    let mut i = 0;
    while i < cnt {
        if unlikely(len + 160 > cap) {
            b.len = len;
            b.grow(160);
            p = b.p;
            cap = b.cap;
        }
        let v = rdi(items, i);
        let t = ob_type(v);
        if INDENT {
            len = indent_at(p, len, depth, i > 0);
        } else if i > 0 {
            *p.add(len) = b',';
            len += 1;
        }
        if t == t_int {
            let r = int_fast(p, len, v);
            if r != NOT_FAST {
                len = r;
                i += 1;
                continue;
            }
        } else if t == t_float {
            len += float_at(p.add(len), v);
            i += 1;
            continue;
        } else if v == none_addr {
            store8(p, len, NULL_WORD);
            len += 4;
            i += 1;
            continue;
        }
        if t == t_str {
            let (vsrc, vsz) = str_src(v);
            if unlikely(vsrc == 0) {
                b.len = len;
                if SOCKET {
                    if !write_surrogate_string(b, v) {
                        return false;
                    }
                    p = b.p;
                    len = b.len;
                    cap = b.cap;
                    i += 1;
                    continue;
                }
                return false;
            }
            let vneed = vsz * 6 + 66;
            if unlikely(len + vneed > cap) {
                b.len = len;
                b.grow(vneed);
                p = b.p;
                cap = b.cap;
            }
            len = escape_at(p, len, vsrc, vsz);
            i += 1;
            continue;
        }
        // Literals and empty containers without the generic dispatch and a nested call.
        if (t == t_dict || t == t_list) && ob_size(v) == 0 {
            *p.add(len) = if t == t_dict { b'{' } else { b'[' };
            *p.add(len + 1) = if t == t_dict { b'}' } else { b']' };
            len += 2;
            i += 1;
            continue;
        }
        if t == ctx.t_bool {
            let is_true = v == ctx.true_addr;
            store8(p, len, if is_true { TRUE_WORD } else { FALSE_WORD });
            len += if is_true { 4 } else { 5 };
            i += 1;
            continue;
        }
        // Short leaf lists of scalars (coordinate pairs, small vectors, rows) are
        // written in place, without the nested call. Nothing here runs Python
        // code. Anything else inside rewinds and takes the general path.
        if !INDENT && (t == t_list || t == ctx.t_tuple) && depth < 255 {
            let inner_count = ob_size(v);
            if (1..=16).contains(&inner_count) {
                let inner = if t == t_list { list_items(v) } else { tuple_items(v) };
                let start = len;
                let need = inner_count * 27 + 48;
                if unlikely(len + need > cap) {
                    b.len = len;
                    b.grow(need);
                    p = b.p;
                    cap = b.cap;
                }
                *p.add(len) = b'[';
                len += 1;
                // All floats (coordinates, vectors): the tightest loop.
                let mut numeric = true;
                for j in 0..inner_count {
                    numeric &= ob_type(rdi(inner, j)) == t_float;
                }
                if numeric {
                    len = if inner_count == 2 {
                        float_pair_at(p, len, inner)
                    } else {
                        leaf_floats_at(p, len, inner, inner_count)
                    };
                    *p.add(len) = b']';
                    len += 1;
                    i += 1;
                    continue;
                }
                let mut leaf = true;
                for j in 0..inner_count {
                    let e = rdi(inner, j);
                    let et = ob_type(e);
                    if j > 0 {
                        *p.add(len) = b',';
                        len += 1;
                    }
                    if et == t_int {
                        let r = int_fast(p, len, e);
                        if r == NOT_FAST {
                            leaf = false;
                            break;
                        }
                        len = r;
                    } else if et == t_str {
                        let (esrc, esz) = str_src(e);
                        if unlikely(esrc == 0) {
                            leaf = false;
                            break;
                        }
                        let eneed = esz * 6 + 66;
                        if unlikely(len + eneed > cap) {
                            b.len = len;
                            b.grow(eneed);
                            p = b.p;
                            cap = b.cap;
                        }
                        len = escape_at(p, len, esrc, esz);
                    } else if et == t_float {
                        len += float_at(p.add(len), e);
                    } else if e == none_addr {
                        store8(p, len, NULL_WORD);
                        len += 4;
                    } else if et == ctx.t_bool {
                        let is_true = e == ctx.true_addr;
                        store8(p, len, if is_true { TRUE_WORD } else { FALSE_WORD });
                        len += if is_true { 4 } else { 5 };
                    } else {
                        leaf = false;
                        break;
                    }
                }
                if leaf {
                    *p.add(len) = b']';
                    len += 1;
                    i += 1;
                    continue;
                }
                len = start;
            }
        }
        b.len = len;
        if !ser_value::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, v, depth) {
            return false;
        }
        if is_list {
            if ob_size(o) != cnt {
                b.err = ERR_MUTATED;
                return false;
            }
            items = list_items(o);
        }
        p = b.p;
        len = b.len;
        cap = b.cap;
        i += 1;
    }
    b.len = len;
    if INDENT && cnt > 0 {
        close_indent(b, depth - 1);
    }
    put_byte(b, b']');
    true
}

// ---------------- dicts ----------------

/// A sorted dict and a dict with keys that are not str. The C code makes a
/// snapshot of the entries as records {key, value, utf8, length}: owned
/// references, a native sort and the key text. The compact writer reads the
/// records in place of the live table.
#[inline(never)]
unsafe fn ser_dict_records<const NONSTR: bool, const SORT: bool, const SOCKET: bool, const INDENT: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    // A key conversion can call Python code, which pins ancestors[1..depth]: this dict too.
    *(ctx.ancestors as *mut usize).add(depth) = o;
    let mut storage = MaybeUninit::<[usize; 128]>::uninit();
    let storage = storage.as_mut_ptr() as usize;
    let nonstr = NONSTR && dict_has_general_keys(o);
    let items = yjson_dict_records(
        ctx.request,
        o,
        c_int::from(SORT),
        c_int::from(nonstr),
        storage,
        31,
        ctx.ancestors,
        depth as c_long,
    );
    if items == 0 {
        return false;
    }
    let count = ob_size(o);
    let ok = ser_dict_items::<NONSTR, SORT, SOCKET, true, INDENT, false>(b, ctx, o, depth, items);
    yjson_release_records(items, count as c_long, storage);
    ok
}

/// Copies a key that this call wrote before from the output.
#[inline(always)]
unsafe fn copy_cached(p: *mut u8, len: usize, off: usize, size: usize) {
    if size <= 32 {
        // One 32-byte load, then one store: the ranges may overlap.
        let chunk = (p.add(off) as *const [u8; 32]).read_unaligned();
        (p.add(len) as *mut [u8; 32]).write_unaligned(chunk);
    } else {
        core::ptr::copy_nonoverlapping(p.add(off), p.add(len), size);
    }
}

/// The dict loop. `RECORDS` reads the snapshot `sorted_items` in place of the
/// table. `SKIP_PRIVATE` is the instance dict of a dataclass: an attribute
/// that starts with `_` is not written.
#[inline(never)]
unsafe fn ser_dict_items<
    const NONSTR: bool,
    const SORT: bool,
    const SOCKET: bool,
    const RECORDS: bool,
    const INDENT: bool,
    const SKIP_PRIVATE: bool,
>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
    sorted_items: usize,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    *(ctx.ancestors as *mut usize).add(depth) = o;
    let t_str = ctx.t_str;
    let t_int = ctx.t_int;
    let t_float = ctx.t_float;
    let none_addr = ctx.none_addr;
    let t_dict = ctx.t_dict;
    let t_list = ctx.t_list;
    put_byte(b, b'{');
    let mut p = b.p;
    let mut len = b.len;
    let mut cap = b.cap;
    let mut pos: isize = 0;
    let mut k: usize = 0;
    let mut v: usize = 0;
    let mut first = true;
    let kc = ctx.kc;
    let mut gen = *(kc as *const usize);
    let count = ob_size(o);
    // ma_used: stop after that many items, as orjson does (no final PyDict_Next call).
    let mut remaining = count;
    let keys0 = dict_keys(o);
    let mut walk = DictWalk::new(o, keys0);
    while remaining > 0 {
        remaining -= 1;
        if RECORDS {
            k = rdi(sorted_items, pos as usize * 4);
            v = rdi(sorted_items, pos as usize * 4 + 1);
            pos += 1;
        } else {
            // A table the walk can read always gives ma_used live entries. An
            // empty walk means PyDict_Next.
            let entry = walk.next();
            if likely(entry != 0) {
                k = rdb(entry, 0);
                v = rdb(entry, 8);
            } else if unlikely(
                ffi::PyDict_Next(o as *mut ffi::PyObject, &mut pos, (&raw mut k).cast(), (&raw mut v).cast()) == 0,
            ) {
                b.len = len;
                b.err = ERR_MUTATED;
                return false;
            }
            if unlikely(ob_type(k) != t_str)
                && ffi::PyType_IsSubtype(ob_type(k) as *mut ffi::PyTypeObject, t_str as *mut ffi::PyTypeObject) == 0
            {
                b.len = len;
                b.err = if NONSTR { ERR_MUTATED } else { ERR_KEY };
                return false;
            }
        }
        if SKIP_PRIVATE {
            let (ksrc0, ksz0) = str_src(k);
            if ksz0 > 0 && *(ksrc0 as *const u8) == b'_' {
                continue;
            }
        }
        if RECORDS {
            // The key text comes from the record: utf8 bytes, or (negative
            // length) a complete JSON string written as it is. A key that is
            // not a str can own a temporary text object: its address must not
            // go into the cache.
            let ksrc = rdi(sorted_items, pos as usize * 4 - 2);
            let ksz = rdi(sorted_items, pos as usize * 4 - 1) as isize;
            let klen = ksz.unsigned_abs();
            if unlikely(len + klen * 6 + 160 > cap) {
                b.len = len;
                b.grow(klen * 6 + 160);
                p = b.p;
                cap = b.cap;
            }
            if INDENT {
                len = indent_at(p, len, depth, !first);
            } else if !first {
                *p.add(len) = b',';
                len += 1;
            }
            first = false;
            if unlikely(ksz < 0) {
                core::ptr::copy_nonoverlapping(ksrc as *const u8, p.add(len), klen);
                len += klen;
            } else if NONSTR {
                len = escape_at(p, len, ksrc, klen);
            } else {
                let slot = (kc + 8 + ((k >> 4) & 511) * 24) as *mut usize;
                let meta = *slot.add(2);
                if *slot == k && (meta >> 16) == gen {
                    let hit = meta & 0xFFFF;
                    copy_cached(p, len, *slot.add(1), hit);
                    len += hit;
                } else {
                    let kstart = len;
                    len = escape_at(p, len, ksrc, klen);
                    let kl = len - kstart;
                    if kl <= 0xFFFF {
                        *slot = k;
                        *slot.add(1) = kstart;
                        *slot.add(2) = (gen << 16) | kl;
                    }
                }
            }
        } else {
            // The key cache: a key written before in this call is copied from the output.
            let slot = (kc + 8 + ((k >> 4) & 511) * 24) as *mut usize;
            let meta = *slot.add(2);
            if *slot == k && (meta >> 16) == gen {
                let klen = meta & 0xFFFF;
                if unlikely(len + klen + 160 > cap) {
                    b.len = len;
                    b.grow(klen + 160);
                    p = b.p;
                    cap = b.cap;
                }
                if INDENT {
                    len = indent_at(p, len, depth, !first);
                } else if !first {
                    *p.add(len) = b',';
                    len += 1;
                }
                first = false;
                copy_cached(p, len, *slot.add(1), klen);
                len += klen;
            } else {
                let (ksrc, ksz) = str_src(k);
                if SOCKET {
                    b.len = len;
                    if INDENT {
                        indent_sep(b, depth, !first);
                    } else if !first {
                        put_byte(b, b',');
                    }
                    first = false;
                    let written =
                        if unlikely(ksrc == 0) { write_surrogate_string(b, k) } else { write_cached_key(b, ctx, k) };
                    if !written {
                        return false;
                    }
                    b.ensure(160);
                    p = b.p;
                    len = b.len;
                    cap = b.cap;
                } else {
                    if unlikely(ksrc == 0) {
                        b.len = len;
                        return false;
                    }
                    let need = ksz * 6 + 160;
                    if unlikely(len + need > cap) {
                        b.len = len;
                        b.grow(need);
                        p = b.p;
                        cap = b.cap;
                    }
                    if INDENT {
                        len = indent_at(p, len, depth, !first);
                    } else if !first {
                        *p.add(len) = b',';
                        len += 1;
                    }
                    first = false;
                    let kstart = len;
                    len = escape_at(p, len, ksrc, ksz);
                    let kl = len - kstart;
                    if kl <= 0xFFFF {
                        *slot = k;
                        *slot.add(1) = kstart;
                        *slot.add(2) = (gen << 16) | kl;
                    }
                }
            }
        }
        *p.add(len) = b':';
        if INDENT {
            *p.add(len + 1) = b' ';
            len += 2;
        } else {
            len += 1;
        }
        let t = ob_type(v);
        if t == t_str {
            let (vsrc, vsz) = str_src(v);
            if unlikely(vsrc == 0) {
                b.len = len;
                if SOCKET {
                    if !write_surrogate_string(b, v) {
                        return false;
                    }
                    b.ensure(160);
                    p = b.p;
                    len = b.len;
                    cap = b.cap;
                    continue;
                }
                return false;
            }
            let vneed = vsz * 6 + 66;
            if unlikely(len + vneed > cap) {
                b.len = len;
                b.grow(vneed);
                p = b.p;
                cap = b.cap;
            }
            len = escape_at(p, len, vsrc, vsz);
            continue;
        }
        if t == t_int {
            let r = int_fast(p, len, v);
            if r != NOT_FAST {
                len = r;
                continue;
            }
        } else if t == t_float {
            len += float_at(p.add(len), v);
            continue;
        } else if v == none_addr {
            store8(p, len, NULL_WORD);
            len += 4;
            continue;
        } else if (t == t_dict || t == t_list) && ob_size(v) == 0 {
            *p.add(len) = if t == t_dict { b'{' } else { b'[' };
            *p.add(len + 1) = if t == t_dict { b'}' } else { b']' };
            len += 2;
            continue;
        } else if t == ctx.t_bool {
            let is_true = v == ctx.true_addr;
            store8(p, len, if is_true { TRUE_WORD } else { FALSE_WORD });
            len += if is_true { 4 } else { 5 };
            continue;
        }
        b.len = len;
        if !ser_value::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, v, depth) {
            return false;
        }
        // A callback may have changed the dict: a resize replaces the key table.
        if !RECORDS && unlikely(dict_keys(o) != keys0 || ob_size(o) != count) {
            b.err = ERR_MUTATED;
            return false;
        }
        gen = *(kc as *const usize);
        p = b.p;
        len = b.len;
        cap = b.cap;
    }
    b.len = len;
    if INDENT && count > 0 {
        close_indent(b, depth - 1);
    }
    put_byte(b, b'}');
    true
}

// ---------------- cold features and the option walker ----------------

/// The objects that no writer knows: dataclasses from their plan, then the C
/// code (`default`, Enum, Fragment and the errors).
#[inline(never)]
unsafe fn ser_fallback<
    const NONSTR: bool,
    const SORT: bool,
    const SOCKET: bool,
    const INDENT: bool,
    const CONFIG: bool,
>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    if depth > 254 {
        b.err = ERR_RECURSION;
        return false;
    }
    // Dataclasses first, from here and not from `ser_value`: a call site in the
    // inlined dispatch would cost each container loop registers.
    if !CONFIG && ctx.option & OPT_PASSTHROUGH_DATACLASS == 0 {
        let plan = yjson_dataclass_plan(o);
        if plan != 0 {
            return ser_dataclass::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, o, plan, depth + 1);
        }
    }
    // `default` may nest 255 deep. The count is in the C request, which raises the error.
    let conversions = (ctx.request + ctx.conv_off) as *mut i32;
    if unlikely(*conversions >= 255) {
        return yjson_enter_fallback(ctx.request) != 0;
    }
    *conversions += 1;
    let mut fragment: c_int = 0;
    let converted = yjson_convert(ctx.request, o, &mut fragment, ctx.ancestors, depth as c_long);
    if converted == 0 {
        *conversions -= 1;
        return false;
    }
    let ok;
    if fragment == 1 {
        let size = ob_size(converted);
        b.ensure(size);
        core::ptr::copy_nonoverlapping(bytes_data(converted), b.p.add(b.len), size);
        b.len += size;
        ok = true;
    } else {
        // A temporary key and a reentrant callback must not use the offsets of another output.
        let generation = ctx.kc as *mut usize;
        *generation += 1;
        ok = if CONFIG {
            if fragment == 2 {
                ser_configured_dict::<INDENT, SORT, SOCKET>(b, ctx, converted, depth, true)
            } else {
                ser_configured::<INDENT, SORT, SOCKET>(b, ctx, converted, depth)
            }
        } else if fragment == 2 {
            // The fields of a dataclass keep their declaration order: no sort.
            ser_dict_items::<NONSTR, SORT, SOCKET, false, INDENT, false>(b, ctx, converted, depth + 1, 0)
        } else if fragment == 3 {
            // The dict of a dataclass instance: its order, without the `_` attributes.
            ser_dict_items::<NONSTR, SORT, SOCKET, false, INDENT, true>(b, ctx, converted, depth + 1, 0)
        } else {
            ser_value::<NONSTR, SORT, SOCKET, INDENT>(b, ctx, converted, depth)
        };
        *generation += 1;
    }
    ffi::Py_DecRef(converted as *mut ffi::PyObject);
    *conversions -= 1;
    ok
}

/// An optional `,`, then a newline and `2 * depth` spaces: one reservation
/// and, to depth 3, one 8-byte store.
#[inline(always)]
unsafe fn indent_sep(b: &mut Buf, depth: usize, comma: bool) {
    let size = usize::from(comma) + 1 + depth * 2;
    if likely(size <= 8) {
        // Reserve the full store. The next token writes on the bytes after `size`.
        b.ensure(8);
        store8(b.p, b.len, if comma { 0x2020_2020_2020_0A2C } else { 0x2020_2020_2020_200A });
        b.len += size;
        return;
    }
    b.ensure(size);
    if comma {
        *b.p.add(b.len) = b',';
        b.len += 1;
    }
    *b.p.add(b.len) = b'\n';
    core::ptr::write_bytes(b.p.add(b.len + 1), b' ', depth * 2);
    b.len += 1 + depth * 2;
}

/// The key text of a record: utf8 to escape, or a complete JSON string (negative length).
#[inline(always)]
unsafe fn write_key_text(b: &mut Buf, src: usize, size: isize) {
    let length = size.unsigned_abs();
    if unlikely(size < 0) {
        b.ensure(length);
        core::ptr::copy_nonoverlapping(src as *const u8, b.p.add(b.len), length);
        b.len += length;
        return;
    }
    b.ensure(length * 6 + 66);
    b.len = escape_at(b.p, b.len, src, length);
}

#[inline(always)]
unsafe fn ser_configured_child<const INDENT: bool, const SORT: bool, const SOCKET: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    if INDENT {
        if depth > 255 {
            b.err = ERR_RECURSION;
            return false;
        }
        let tp = ob_type(o);
        if tp == ctx.t_str {
            return write_str::<SOCKET>(b, o);
        }
        if tp == ctx.t_float {
            write_float(b, o);
            return true;
        }
        if tp == ctx.t_int {
            if ctx.option & OPT_STRICT_INTEGER != 0 && yjson_strict_integer(o) == 0 {
                return false;
            }
            if SOCKET {
                return write_socket_integer(b, ctx, o, depth);
            }
            return write_int::<false>(b, o);
        }
        if o == ctx.none_addr || tp == ctx.t_bool {
            return ser_value::<false, false, SOCKET, false>(b, ctx, o, depth);
        }
    }
    ser_configured::<INDENT, SORT, SOCKET>(b, ctx, o, depth)
}

/// The generic walker for OPT_STRICT_INTEGER and OPT_PASSTHROUGH_SUBCLASS, and
/// for indented output nested 60 deep and more.
#[inline(never)]
pub unsafe fn ser_configured<const INDENT: bool, const SORT: bool, const SOCKET: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    if depth > 255 {
        b.err = ERR_RECURSION;
        return false;
    }
    if !INDENT {
        let option = ctx.option;
        if option & (OPT_STRICT_INTEGER | OPT_PASSTHROUGH_SUBCLASS) == 0 {
            if option & OPT_NON_STR_KEYS != 0 {
                return ser_value::<true, SORT, SOCKET, false>(b, ctx, o, depth);
            }
            return ser_value::<false, SORT, SOCKET, false>(b, ctx, o, depth);
        }
    }
    let tp = ob_type(o);
    if tp == ctx.t_str {
        return write_str::<SOCKET>(b, o);
    }
    if tp == ctx.t_int {
        if ctx.option & OPT_STRICT_INTEGER != 0 && yjson_strict_integer(o) == 0 {
            return false;
        }
        if SOCKET {
            return write_socket_integer(b, ctx, o, depth);
        }
        return write_int::<false>(b, o);
    }
    if tp == ctx.t_float {
        write_float(b, o);
        return true;
    }
    if o == ctx.none_addr || tp == ctx.t_bool {
        return ser_value::<false, false, SOCKET, false>(b, ctx, o, depth);
    }
    if tp == ctx.t_list || tp == ctx.t_tuple {
        *(ctx.ancestors as *mut usize).add(depth + 1) = o;
        let count = ob_size(o);
        let mut items = if tp == ctx.t_list { list_items(o) } else { tuple_items(o) };
        put_byte(b, b'[');
        for index in 0..count {
            if INDENT {
                indent_sep(b, depth + 1, index > 0);
            } else if index > 0 {
                put_byte(b, b',');
            }
            if !ser_configured_child::<INDENT, SORT, SOCKET>(b, ctx, rdi(items, index), depth + 1) {
                return false;
            }
            if tp == ctx.t_list {
                if ob_size(o) != count {
                    b.err = ERR_MUTATED;
                    return false;
                }
                items = list_items(o);
            }
        }
        if INDENT && count > 0 {
            indent_sep(b, depth, false);
        }
        put_byte(b, b']');
        return true;
    }
    if tp == ctx.t_dict {
        return ser_configured_dict::<INDENT, SORT, SOCKET>(b, ctx, o, depth, false);
    }
    let special = ser_special::<false, SORT, SOCKET, INDENT, false>(b, ctx, o, depth);
    if special != 0 {
        return special > 0;
    }
    if is_numpy_type(tp) {
        return ser_numpy::<false, SORT, SOCKET, INDENT, true>(b, ctx, o, depth);
    }
    ser_fallback::<false, SORT, SOCKET, INDENT, true>(b, ctx, o, depth)
}

#[inline(never)]
unsafe fn ser_configured_dict<const INDENT: bool, const SORT: bool, const SOCKET: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
    skip_sort: bool,
) -> bool {
    *(ctx.ancestors as *mut usize).add(depth + 1) = o;
    let general = dict_has_general_keys(o);
    let nonstr = ctx.option & OPT_NON_STR_KEYS != 0 && general;
    let sort = SORT && !skip_sort;
    if !sort && !nonstr {
        return ser_configured_dict_direct::<INDENT, SORT, SOCKET>(b, ctx, o, depth);
    }
    let mut storage = MaybeUninit::<[usize; 128]>::uninit();
    let storage = storage.as_mut_ptr() as usize;
    let items = yjson_dict_records(
        ctx.request,
        o,
        c_int::from(sort),
        c_int::from(nonstr),
        storage,
        31,
        ctx.ancestors,
        (depth + 1) as c_long,
    );
    if items == 0 {
        return false;
    }
    let count = ob_size(o);
    let mut ok = true;
    put_byte(b, b'{');
    for index in 0..count {
        let record = items + index * 32;
        if INDENT {
            indent_sep(b, depth + 1, index > 0);
        } else if index > 0 {
            put_byte(b, b',');
        }
        write_key_text(b, rdb(record, 16), rdb(record, 24) as isize);
        if INDENT {
            b.ensure(2);
            *b.p.add(b.len) = b':';
            *b.p.add(b.len + 1) = b' ';
            b.len += 2;
        } else {
            put_byte(b, b':');
        }
        if !ser_configured_child::<INDENT, SORT, SOCKET>(b, ctx, rdb(record, 8), depth + 1) {
            ok = false;
            break;
        }
    }
    yjson_release_records(items, count as c_long, storage);
    if !ok {
        return false;
    }
    if INDENT && count > 0 {
        indent_sep(b, depth, false);
    }
    put_byte(b, b'}');
    true
}

#[inline(never)]
unsafe fn ser_configured_dict_direct<const INDENT: bool, const SORT: bool, const SOCKET: bool>(
    b: &mut Buf,
    ctx: &Ctx,
    o: usize,
    depth: usize,
) -> bool {
    let count = ob_size(o);
    let mut position: isize = 0;
    let mut key: usize = 0;
    let mut value: usize = 0;
    let keys0 = dict_keys(o);
    let mut walk = DictWalk::new(o, keys0);
    put_byte(b, b'{');
    for index in 0..count {
        let entry = walk.next();
        if likely(entry != 0) {
            key = rdb(entry, 0);
            value = rdb(entry, 8);
        } else if ffi::PyDict_Next(
            o as *mut ffi::PyObject,
            &mut position,
            (&raw mut key).cast(),
            (&raw mut value).cast(),
        ) == 0
        {
            b.err = ERR_MUTATED;
            return false;
        }
        if ob_type(key) != ctx.t_str
            && ffi::PyType_IsSubtype(ob_type(key) as *mut ffi::PyTypeObject, ctx.t_str as *mut ffi::PyTypeObject) == 0
        {
            b.err = ERR_KEY;
            return false;
        }
        if INDENT {
            indent_sep(b, depth + 1, index > 0);
            if !write_cached_key(b, ctx, key) {
                return false;
            }
            b.ensure(2);
            *b.p.add(b.len) = b':';
            *b.p.add(b.len + 1) = b' ';
            b.len += 2;
        } else {
            if index > 0 {
                put_byte(b, b',');
            }
            if !write_str::<SOCKET>(b, key) {
                return false;
            }
            put_byte(b, b':');
        }
        if !ser_configured_child::<INDENT, SORT, SOCKET>(b, ctx, value, depth + 1) {
            return false;
        }
        // A callback may have changed the dict: a resize replaces the key table.
        if unlikely(dict_keys(o) != keys0 || ob_size(o) != count) {
            b.err = ERR_MUTATED;
            return false;
        }
    }
    if INDENT && count > 0 {
        indent_sep(b, depth, false);
    }
    put_byte(b, b'}');
    true
}

/// Writes a str key through the key cache.
#[inline(always)]
unsafe fn write_cached_key(b: &mut Buf, ctx: &Ctx, key: usize) -> bool {
    let generation = *(ctx.kc as *const usize);
    let slot = (ctx.kc + 8 + ((key >> 4) & 511) * 24) as *mut usize;
    let meta = *slot.add(2);
    if *slot == key && (meta >> 16) == generation {
        let size = meta & 0xFFFF;
        b.ensure(if size <= 32 { 32 } else { size });
        copy_cached(b.p, b.len, *slot.add(1), size);
        b.len += size;
        return true;
    }
    let start = b.len;
    if !write_str::<false>(b, key) {
        return false;
    }
    let size = b.len - start;
    if size <= 0xFFFF {
        *slot = key;
        *slot.add(1) = start;
        *slot.add(2) = (generation << 16) | size;
    }
    true
}
