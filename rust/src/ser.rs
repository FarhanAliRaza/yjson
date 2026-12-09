//! The compact writers of `src/yjson.mojo`, ported one for one.
//!
//! Ported: the output buffer, strings, integers, `ser_list`, `ser_dict_items`
//! and `ser_value` for the default options. Not ported yet: the numeric list
//! batches, the Mojo float writer (the `zmij` crate formats floats here),
//! options, `default`, dataclasses, datetime, UUID, Enum, NumPy, `Fragment`.
//!
//! Each function reads CPython objects at the offsets `build.rs` probes. The
//! module checks them against live objects at import.

use core::ffi::{c_char, c_int};
use pyo3_ffi as ffi;

use crate::layout::*;

extern "C" {
    /// Not exported by pyo3-ffi. CPython keeps it for extension modules.
    fn _PyBytes_Resize(bytes: *mut *mut ffi::PyObject, size: isize) -> c_int;
}

const STR_COMPACT: u32 = 0x20;
const STR_ASCII: u32 = 0x40;
const FLAG_LONG_SUBCLASS: usize = 1 << 24;
const FLAG_UNICODE_SUBCLASS: usize = 1 << 28;
const SCRATCH_CAP: usize = 2048;
/// `int_fast` returns this for an int that is not compact.
const NOT_FAST: usize = usize::MAX;

pub const ERR_INTEGER_OR_STR: u32 = 2;
pub const ERR_RECURSION: u32 = 3;
pub const ERR_KEY: u32 = 4;
pub const ERR_TYPE: u32 = 5;
pub const ERR_MUTATED: u32 = 8;

#[cold]
#[inline(never)]
fn cold() {}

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
unsafe fn rdi(addr: usize, index: usize) -> usize {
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
unsafe fn bytes_data(o: usize) -> *mut u8 {
    (o + BYTES_DATA) as *mut u8
}

// ---------------- output buffer: writes into a bytes object, no final copy ----------------

/// A small result uses this buffer and is copied once. The 256 spare bytes
/// take the fixed-width stores the writers make past the end.
static mut SCRATCH: [u8; SCRATCH_CAP + 256] = [0; SCRATCH_CAP + 256];
static mut SCRATCH_BUSY: bool = false;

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
        if !SCRATCH_BUSY {
            SCRATCH_BUSY = true;
            return Buf { obj: 0, p: (&raw mut SCRATCH).cast(), len: 0, cap: SCRATCH_CAP, err: 0 };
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
            SCRATCH_BUSY = false;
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
            SCRATCH_BUSY = false;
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
            SCRATCH_BUSY = false;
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
    pub ancestors: usize,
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

#[inline(always)]
unsafe fn write_str(b: &mut Buf, o: usize) -> bool {
    let (src, sz) = str_src(o);
    if unlikely(src == 0) {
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
unsafe fn put_u64(dst: *mut u8, n: usize, v: u64) -> usize {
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

#[inline(always)]
unsafe fn write_int(b: &mut Buf, o: usize) -> bool {
    let tag = long_tag(o);
    if tag >= 16 {
        return write_long_int(b, o, tag);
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

/// CPython stores the magnitude in little-endian base-2^30 digits.
#[inline(never)]
unsafe fn write_long_int(b: &mut Buf, o: usize, tag: usize) -> bool {
    let count = tag >> 3;
    if unlikely(count > 3) {
        b.err = ERR_INTEGER_OR_STR;
        return false;
    }
    let digits = long_digits(o);
    let mut magnitude = *digits as u64 | ((*digits.add(1) as u64) << 30);
    if count == 3 {
        let high = *digits.add(2);
        if unlikely(high >= 16) {
            b.err = ERR_INTEGER_OR_STR;
            return false;
        }
        magnitude |= (high as u64) << 60;
    }
    let negative = tag & 3 == 2;
    if unlikely(negative && magnitude > 1u64 << 63) {
        b.err = ERR_INTEGER_OR_STR;
        return false;
    }
    b.ensure(40);
    if negative {
        *b.p.add(b.len) = b'-';
        b.len += 1;
    }
    b.len = put_u64(b.p, b.len, magnitude);
    true
}

// ---------------- floats ----------------

/// Writes the shortest round-trip text of a float and returns its length (at
/// most 24 bytes). The Mojo float writer is not ported yet; `zmij` is the
/// same algorithm.
#[inline(never)]
unsafe fn float_bits_at(dst: *mut u8, bits: u64) -> usize {
    let value = f64::from_bits(bits);
    if unlikely(!value.is_finite()) {
        let text: &[u8] = if value.is_nan() {
            b"NaN"
        } else if value > 0.0 {
            b"Infinity"
        } else {
            b"-Infinity"
        };
        core::ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len());
        return text.len();
    }
    let mut buffer = zmij::Buffer::new();
    let text = buffer.format_finite(value);
    core::ptr::copy_nonoverlapping(text.as_ptr(), dst, text.len());
    text.len()
}

#[inline(always)]
unsafe fn float_at(dst: *mut u8, o: usize) -> usize {
    float_bits_at(dst, float_bits(o))
}

// ---------------- containers ----------------

#[inline(always)]
unsafe fn put_byte(b: &mut Buf, c: u8) {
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

#[inline(never)]
unsafe fn ser_list(b: &mut Buf, ctx: &Ctx, o: usize, depth: usize, is_list: bool) -> bool {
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
        if i > 0 {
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
        if (t == t_list || t == ctx.t_tuple) && depth < 255 {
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
        if !ser_value(b, ctx, v, depth) {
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
unsafe fn ser_dict_items(b: &mut Buf, ctx: &Ctx, o: usize, depth: usize) -> bool {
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
    let gen = *(kc as *const usize);
    let count = ob_size(o);
    // ma_used: stop after that many items, as orjson does (no final PyDict_Next call).
    let mut remaining = count;
    let keys0 = dict_keys(o);
    let mut walk = DictWalk::new(o, keys0);
    while remaining > 0 {
        remaining -= 1;
        // A table the walk can read always gives ma_used live entries. An empty
        // walk means PyDict_Next.
        let entry = walk.next();
        if likely(entry != 0) {
            k = rdb(entry, 0);
            v = rdb(entry, 8);
        } else if unlikely(
            ffi::PyDict_Next(
                o as *mut ffi::PyObject,
                &mut pos,
                (&raw mut k).cast(),
                (&raw mut v).cast(),
            ) == 0,
        ) {
            b.len = len;
            b.err = ERR_MUTATED;
            return false;
        }
        if unlikely(ob_type(k) != t_str)
            && ffi::PyType_IsSubtype(ob_type(k) as *mut ffi::PyTypeObject, t_str as *mut ffi::PyTypeObject) == 0
        {
            b.len = len;
            b.err = ERR_KEY;
            return false;
        }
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
            if !first {
                *p.add(len) = b',';
                len += 1;
            }
            first = false;
            let off = *slot.add(1);
            if klen <= 32 {
                // One 32-byte load, then one store: the ranges may overlap.
                let chunk = (p.add(off) as *const [u8; 32]).read_unaligned();
                (p.add(len) as *mut [u8; 32]).write_unaligned(chunk);
            } else {
                core::ptr::copy_nonoverlapping(p.add(off), p.add(len), klen);
            }
            len += klen;
        } else {
            let (ksrc, ksz) = str_src(k);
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
            if !first {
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
        *p.add(len) = b':';
        len += 1;
        let t = ob_type(v);
        if t == t_str {
            let (vsrc, vsz) = str_src(v);
            if unlikely(vsrc == 0) {
                b.len = len;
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
        if !ser_value(b, ctx, v, depth) {
            return false;
        }
        // A callback may have changed the dict: a resize replaces the key table.
        if unlikely(dict_keys(o) != keys0 || ob_size(o) != count) {
            b.err = ERR_MUTATED;
            return false;
        }
        p = b.p;
        len = b.len;
        cap = b.cap;
    }
    b.len = len;
    put_byte(b, b'}');
    true
}

/// Containers first: the list and dict loops write str, int, float, None, bool
/// and empty containers themselves, so this dispatch runs mostly for nested
/// containers and uncommon types.
#[inline(always)]
pub unsafe fn ser_value(b: &mut Buf, ctx: &Ctx, o: usize, depth: usize) -> bool {
    let t = ob_type(o);
    if t == ctx.t_dict {
        return ser_dict_items(b, ctx, o, depth + 1);
    }
    if t == ctx.t_list || t == ctx.t_tuple {
        return ser_list(b, ctx, o, depth + 1, t == ctx.t_list);
    }
    if t == ctx.t_str {
        return write_str(b, o);
    }
    if t == ctx.t_int {
        return write_int(b, o);
    }
    if t == ctx.t_float {
        b.ensure(40);
        b.len += float_at(b.p.add(b.len), o);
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
    // type: they are written here, as orjson writes them.
    let flags = rdb(t, TP_FLAGS);
    if flags & FLAG_LONG_SUBCLASS != 0 {
        return write_int(b, o);
    }
    if flags & FLAG_UNICODE_SUBCLASS != 0 {
        return write_str(b, o);
    }
    unported(b, t)
}

/// A type the Mojo serializer writes and this port does not write yet.
#[cold]
#[inline(never)]
unsafe fn unported(b: &mut Buf, t: usize) -> bool {
    b.err = ERR_TYPE;
    ffi::PyErr_Format(
        ffi::PyExc_TypeError,
        c"yjson_rs does not serialize %s yet".as_ptr(),
        rdb(t, TP_NAME) as *const c_char,
    );
    false
}

/// Sets the Python error of a failed call, as `yjson_error` and `wrap_error`
/// of `src/python_api.c` do. An error that is not a `TypeError` (a str with a
/// lone surrogate raises `UnicodeEncodeError`) becomes a `TypeError` with the
/// same text and the first error as its cause.
pub unsafe fn raise(code: u32) {
    if ffi::PyErr_Occurred().is_null() {
        let message = match code {
            ERR_RECURSION => c"Recursion limit exceeded",
            ERR_KEY => c"Dict key must be str",
            ERR_TYPE => c"Unsupported type",
            ERR_MUTATED => c"Dictionary changed during serialization",
            _ => c"Integer exceeds 64-bit range or invalid UTF-8 string",
        };
        ffi::PyErr_SetString(ffi::PyExc_TypeError, message.as_ptr());
        return;
    }
    for kept in [ffi::PyExc_TypeError, ffi::PyExc_MemoryError, ffi::PyExc_KeyboardInterrupt, ffi::PyExc_SystemExit] {
        if ffi::PyErr_ExceptionMatches(kept) != 0 {
            return;
        }
    }
    let value = ffi::PyErr_GetRaisedException();
    let message = ffi::PyObject_Str(value);
    let error = if message.is_null() {
        core::ptr::null_mut()
    } else {
        ffi::PyObject_CallOneArg(ffi::PyExc_TypeError, message)
    };
    ffi::Py_XDECREF(message);
    if error.is_null() {
        ffi::Py_DecRef(value);
        return;
    }
    ffi::PyException_SetCause(error, value); // takes the reference to value
    ffi::PyErr_SetObject(ffi::PyExc_TypeError, error);
    ffi::Py_DecRef(error);
}

/// Compares the probed offsets with live objects. A mismatch means this build
/// does not fit the interpreter, and the import must fail.
pub unsafe fn layout_matches(ctx: &Ctx) -> bool {
    let mut ok = true;
    let text = ffi::PyUnicode_FromString(c"yjson".as_ptr()) as usize;
    let number = ffi::PyLong_FromLong(-12345) as usize;
    let real = ffi::PyFloat_FromDouble(1.5) as usize;
    let list = ffi::PyList_New(1) as usize;
    let tuple = ffi::PyTuple_New(1) as usize;
    let dict = ffi::PyDict_New() as usize;
    if text == 0 || number == 0 || real == 0 || list == 0 || tuple == 0 || dict == 0 {
        return false;
    }
    ffi::PyList_SetItem(list as *mut _, 0, ffi::Py_NewRef(ffi::Py_None()));
    ffi::PyTuple_SetItem(tuple as *mut _, 0, ffi::Py_NewRef(ffi::Py_None()));
    let stored = ffi::PyDict_SetItem(dict as *mut _, text as *mut _, number as *mut _) as c_int;
    ok &= stored == 0;
    ok &= ob_type(text) == ctx.t_str && ob_type(number) == ctx.t_int && ob_type(real) == ctx.t_float;
    let (src, size) = str_src(text);
    ok &= src == text + STR_ASCII_DATA && size == 5;
    ok &= core::slice::from_raw_parts(src as *const u8, 5) == b"yjson";
    ok &= long_tag(number) >> 3 == 1 && long_tag(number) & 3 == 2 && *long_digits(number) == 12345;
    ok &= float_bits(real) == 1.5f64.to_bits();
    ok &= ob_size(list) == 1 && rdi(list_items(list), 0) == ctx.none_addr;
    ok &= ob_size(tuple) == 1 && rdi(tuple_items(tuple), 0) == ctx.none_addr;
    ok &= ob_size(dict) == 1;
    let mut walk = DictWalk::new(dict, dict_keys(dict));
    let entry = walk.next();
    ok &= entry != 0 && rdb(entry, 0) == text && rdb(entry, 8) == number && walk.next() == 0;
    ok &= rdb(ctx.t_int, TP_FLAGS) & FLAG_LONG_SUBCLASS != 0;
    ok &= rdb(ctx.t_str, TP_FLAGS) & FLAG_UNICODE_SUBCLASS != 0;
    for object in [text, number, real, list, tuple, dict] {
        ffi::Py_DecRef(object as *mut ffi::PyObject);
    }
    ok
}
