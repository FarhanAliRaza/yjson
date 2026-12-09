//! The parser of `loads`: strict JSON to Python objects, and to dataclasses.
//!
//! A translation of `src/decoder.mojo`, function by function. The C code of
//! `../../src/decoder_api.c` calls the four `yjson_mojo_*` entry points. It
//! owns the Python binding, the annotation plans and the error messages.
//!
//! Each address is an `isize`, as in the source. The input buffer ends with a
//! NUL byte at `end`. The number parser reads to that byte with no length check.
//! A function that returns 0 has set `Parser::err`, or a Python exception.

use core::ffi::{c_char, c_int, c_void};
use core::mem::MaybeUninit;
use core::ptr;
use pyo3_ffi as ffi;

use crate::layout;

extern "C" {
    /// Not public in pyo3-ffi.
    fn _Py_Dealloc(op: *mut ffi::PyObject);
    // ../../src/decoder_api.c: the hooks of the typed path. A `Plan` or a
    // `Field` address goes through unchanged.
    fn yjson_decoder_set_field(obj: isize, field: isize, value: isize) -> c_int;
    fn yjson_decoder_alloc(plan: isize) -> isize;
    fn yjson_decoder_is_int(value: isize) -> c_int;
    fn yjson_decoder_post_init(obj: isize) -> isize;
    // ../../src/decoder_powers.c: the Eisel-Lemire table, two words for each power.
    fn yjson_mojo_powers_table() -> *const u64;
    // libc
    fn malloc(size: usize) -> *mut c_void;
    fn realloc(block: *mut c_void, size: usize) -> *mut c_void;
    fn free(block: *mut c_void);
    fn memcmp(a: *const c_void, b: *const c_void, n: usize) -> c_int;
}

const PLAN_KIND: isize = layout::PLAN_KIND as isize;
const PLAN_ITEM: isize = layout::PLAN_ITEM as isize;
const PLAN_FIELDS: isize = layout::PLAN_FIELDS as isize;
const PLAN_NFIELDS: isize = layout::PLAN_NFIELDS as isize;
const PLAN_SEEN_WORDS: isize = layout::PLAN_SEEN_WORDS as isize;
const PLAN_TABLE: isize = layout::PLAN_TABLE as isize;
const PLAN_MASK: isize = layout::PLAN_MASK as isize;
const PLAN_KEY_INDEX: isize = layout::PLAN_KEY_INDEX as isize;
const PLAN_POST_INIT: isize = layout::PLAN_POST_INIT as isize;
const FIELD_SIZE: isize = layout::FIELD_SIZE as isize;
const FIELD_PLAN: isize = layout::FIELD_PLAN as isize;
const FIELD_DEFAULT_VALUE: isize = layout::FIELD_DEFAULT_VALUE as isize;
const FIELD_DEFAULT_KIND: isize = layout::FIELD_DEFAULT_KIND as isize;
const FIELD_HASH: isize = layout::FIELD_HASH as isize;
const FIELD_LENGTH: isize = layout::FIELD_LENGTH as isize;
const FIELD_BYTES: isize = layout::FIELD_BYTES as isize;
const LIST_ITEMS: isize = layout::LIST_ITEMS as isize;
const STR_LENGTH: isize = layout::STR_LENGTH as isize;
const STR_ASCII_DATA: isize = layout::STR_ASCII_DATA as isize;
const STR_COMPACT_DATA: isize = layout::STR_COMPACT_DATA as isize;

const MAX_DEPTH: isize = 1024;
/// The number of slots of the key cache.
const SLOTS: usize = 2048;
/// The longest key that the key cache holds, in bytes.
const KEY_MAX: isize = 64;
/// The number of values that the stack holds before it moves to the heap.
const INLINE_STACK: usize = 256;

// The error codes. `decode_message` of decoder_api.c has the text of each.
const ERR_EOF: isize = 1;
const ERR_VALUE: isize = 2;
const ERR_UTF8: isize = 3;
const ERR_ESCAPE: isize = 4;
const ERR_CONTROL: isize = 5;
const ERR_SURROGATE: isize = 6;
const ERR_LEADING_ZERO: isize = 7;
const ERR_NUMBER: isize = 8;
const ERR_INF: isize = 9;
const ERR_DEPTH: isize = 10;
const ERR_COMMA: isize = 11;
const ERR_SEPARATOR: isize = 12;
const ERR_KEY: isize = 13;
const ERR_COLON: isize = 14;
const ERR_EMPTY: isize = 15;
const ERR_BOM: isize = 16;
const ERR_TRAILING: isize = 17;
const ERR_MEMORY: isize = 18;
const ERR_LOW_SURROGATE: isize = 19;
const ERR_LONE_SURROGATE: isize = 20;
const ERR_TYPE: isize = 21;
const ERR_MISSING: isize = 22;
const ERR_OBJECT_SEPARATOR: isize = 23;
const ERR_SIGN: isize = 24;

/// The value of each hex digit. Each other byte gives 0xFF.
static HEX: [u8; 256] = {
    let mut table = [0xFFu8; 256];
    let mut i = 0;
    while i < 10 {
        table[48 + i] = i as u8;
        i += 1;
    }
    i = 0;
    while i < 6 {
        table[97 + i] = 10 + i as u8;
        table[65 + i] = 10 + i as u8;
        i += 1;
    }
    table
};

/// The byte after a backslash. 0: invalid. 1: `\u`. Else: the byte that the
/// escape gives.
static ESCAPES: [u8; 256] = {
    let mut table = [0u8; 256];
    table[b'"' as usize] = b'"';
    table[b'\\' as usize] = b'\\';
    table[b'/' as usize] = b'/';
    table[b'b' as usize] = 8;
    table[b'f' as usize] = 12;
    table[b'n' as usize] = 10;
    table[b'r' as usize] = 13;
    table[b't' as usize] = 9;
    table[b'u' as usize] = 1;
    table
};

/// The powers of ten that a double holds exactly.
static EXACT10: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20,
    1e21, 1e22,
];

/// The powers of ten that a `u64` holds.
static POW10: [u64; 20] = {
    let mut table = [1u64; 20];
    let mut i = 1;
    while i < 20 {
        table[i] = table[i - 1] * 10;
        i += 1;
    }
    table
};

/// The state that all calls share. `yjson_mojo_init` makes it.
struct Ctx {
    /// The cached key strings, or 0. The cache owns one reference to each.
    key_cache: [isize; SLOTS],
    /// For each slot: the slot of the key that followed it last time.
    next_slot: [isize; SLOTS],
    /// The slot of the last key, or -1.
    last_slot: isize,
    py_true: isize,
    py_false: isize,
    py_none: isize,
    powers: *const u64,
}

/// The state of one call.
struct Parser {
    start: isize,
    cur: isize,
    end: isize,
    depth: isize,
    err: isize,
    err_plan: isize,
    err_detail: isize,
    err_at: isize,
    /// The items of each open array. Each entry is an owned reference.
    stack: *mut isize,
    stack_len: isize,
    stack_cap: isize,
    /// The first block of the stack. It is on the C stack of `loads_impl`.
    stack_inline: *mut isize,
    /// The bytes of a string after its escapes are decoded.
    scratch: isize,
    scratch_cap: isize,
    /// The UCS-2 characters of a string that is not ASCII. The size is in bytes.
    wide: isize,
    wide_cap: isize,
    ctx: *mut Ctx,
}

impl Parser {
    #[inline(always)]
    fn new(ctx: isize, data: isize, length: isize, inline_stack: *mut isize) -> Parser {
        Parser {
            start: data,
            cur: data,
            end: data + length,
            depth: 0,
            err: 0,
            err_plan: 0,
            err_detail: 0,
            err_at: 0,
            stack: inline_stack,
            stack_len: 0,
            stack_cap: INLINE_STACK as isize,
            stack_inline: inline_stack,
            scratch: 0,
            scratch_cap: 0,
            wide: 0,
            wide_cap: 0,
            ctx: ctx as *mut Ctx,
        }
    }
}

#[cold]
#[inline(never)]
fn cold() {}

/// Tells the compiler that `b` is false in most calls.
#[inline(always)]
fn unlikely(b: bool) -> bool {
    if b {
        cold();
    }
    b
}

#[inline(always)]
unsafe fn rd(a: isize) -> u8 {
    *(a as *const u8)
}

/// Reads eight bytes in memory order. The address can be unaligned.
#[inline(always)]
unsafe fn rd64(a: isize) -> u64 {
    (a as *const u64).read_unaligned()
}

/// Reads eight bytes with the first byte in the low bits.
#[inline(always)]
unsafe fn rd64_le(a: isize) -> u64 {
    u64::from_le(rd64(a))
}

#[inline(always)]
fn obj(a: isize) -> *mut ffi::PyObject {
    a as *mut ffi::PyObject
}

/// Records the error and its byte position. Returns 0.
#[inline(always)]
fn fail(p: &mut Parser, code: isize, at: isize) -> isize {
    p.err = code;
    p.err_at = at - p.start;
    0
}

#[inline(always)]
fn is_space(b: u8) -> bool {
    // JSON whitespace has bits 9, 10, 13 and 32 of the mask.
    b <= 32 && ((0x1_0000_2600u64 >> b) & 1) != 0
}

#[inline(always)]
fn is_digit(b: u8) -> bool {
    b.wrapping_sub(48) < 10
}

// ---- refcounts, as the C macros do them ----
// An immortal object of CPython 3.12 or later has bit 31 of the count set.

#[inline(always)]
unsafe fn incref(o: isize) {
    let p = o as *mut i64;
    let v = *p;
    if (v & 0x8000_0000) != 0 {
        return;
    }
    *p = v + 1;
}

#[inline(always)]
unsafe fn decref(o: isize) {
    let p = o as *mut i64;
    let mut v = *p;
    if (v & 0x8000_0000) != 0 {
        return;
    }
    v -= 1;
    *p = v;
    if v == 0 {
        _Py_Dealloc(obj(o));
    }
}

// ---- scanning ----

/// The 16-byte tests of the scans, with SSE instructions.
#[cfg(all(target_arch = "x86_64", target_feature = "avx2"))]
mod simd {
    use core::arch::x86_64::*;

    /// Gives one bit for each of the 16 bytes at `c` that is not JSON whitespace.
    #[inline(always)]
    pub unsafe fn not_space_mask(c: isize) -> u32 {
        let v = _mm_loadu_si128(c as *const __m128i);
        let white = _mm_or_si128(
            _mm_or_si128(_mm_cmpeq_epi8(v, _mm_set1_epi8(32)), _mm_cmpeq_epi8(v, _mm_set1_epi8(10))),
            _mm_or_si128(_mm_cmpeq_epi8(v, _mm_set1_epi8(13)), _mm_cmpeq_epi8(v, _mm_set1_epi8(9))),
        );
        !(_mm_movemask_epi8(white) as u32) & 0xFFFF
    }

    /// Gives one bit for each of the 16 bytes at `c` that stops a string scan.
    /// See `scan` for the bytes.
    #[inline(always)]
    pub unsafe fn special_mask<const STRICT: bool>(c: isize) -> u32 {
        let v = _mm_loadu_si128(c as *const __m128i);
        let low = if STRICT {
            // Signed: a byte of 0x80 or more is also less than 32.
            _mm_cmpgt_epi8(_mm_set1_epi8(32), v)
        } else {
            _mm_cmpeq_epi8(_mm_min_epu8(v, _mm_set1_epi8(31)), v)
        };
        let special =
            _mm_or_si128(_mm_or_si128(_mm_cmpeq_epi8(v, _mm_set1_epi8(34)), _mm_cmpeq_epi8(v, _mm_set1_epi8(92))), low);
        _mm_movemask_epi8(special) as u32
    }

    /// Writes the eight bytes at `src` as eight 16-bit characters.
    #[inline(always)]
    pub unsafe fn widen8(src: isize, dst: *mut u16) {
        _mm_storeu_si128(dst as *mut __m128i, _mm_cvtepu8_epi16(_mm_loadl_epi64(src as *const __m128i)));
    }

    /// Writes eight 16-bit characters as eight bytes. Each character is less
    /// than 0x100.
    #[inline(always)]
    pub unsafe fn narrow8(src: *const u16, dst: *mut u8) {
        let v = _mm_loadu_si128(src as *const __m128i);
        _mm_storel_epi64(dst as *mut __m128i, _mm_packus_epi16(v, v));
    }
}

/// The 16-byte tests of the scans, for a target that has no AVX2.
#[cfg(not(all(target_arch = "x86_64", target_feature = "avx2")))]
mod simd {
    /// Gives one bit for each of the 16 bytes at `c` that is not JSON whitespace.
    #[inline(always)]
    pub unsafe fn not_space_mask(c: isize) -> u32 {
        let mut mask = 0;
        for i in 0..16 {
            let b = *((c + i) as *const u8);
            mask |= u32::from(!(b == 32 || b == 10 || b == 13 || b == 9)) << i;
        }
        mask
    }

    /// Gives one bit for each of the 16 bytes at `c` that stops a string scan.
    /// See `scan` for the bytes.
    #[inline(always)]
    pub unsafe fn special_mask<const STRICT: bool>(c: isize) -> u32 {
        let mut mask = 0;
        for i in 0..16 {
            let b = *((c + i) as *const u8);
            mask |= u32::from(b == 34 || b == 92 || b < 32 || (STRICT && b >= 128)) << i;
        }
        mask
    }

    /// Writes the eight bytes at `src` as eight 16-bit characters.
    #[inline(always)]
    pub unsafe fn widen8(src: isize, dst: *mut u16) {
        for i in 0..8 {
            *dst.add(i) = u16::from(*(src as *const u8).add(i));
        }
    }

    /// Writes eight 16-bit characters as eight bytes. Each character is less
    /// than 0x100.
    #[inline(always)]
    pub unsafe fn narrow8(src: *const u16, dst: *mut u8) {
        for i in 0..8 {
            *dst.add(i) = *src.add(i) as u8;
        }
    }
}

/// Skips a run of whitespace. `skip_space` calls it after the first byte.
#[inline(never)]
unsafe fn skip_space_run(c0: isize, end: isize) -> isize {
    let mut c = c0;
    // The space test and the other exits stay as separate branches. One
    // combined test compiles to shifts and conditional moves.
    for _ in 0..2 {
        if c >= end {
            return c;
        }
        let b = rd(c);
        if unlikely(b != 32) {
            if b > 13 {
                return c;
            }
            // Without bit 2, CR (13) becomes TAB (9).
            if b != 10 && (b & 0xFB) != 9 {
                return c;
            }
        }
        c += 1;
    }
    // Indentation: 16 bytes for each step.
    while end - c >= 16 {
        let mask = simd::not_space_mask(c);
        if mask != 0 {
            return c + mask.trailing_zeros() as isize;
        }
        c += 16;
    }
    while c < end {
        let b = rd(c);
        if unlikely(b != 32) {
            if b > 13 {
                break;
            }
            if b != 10 && (b & 0xFB) != 9 {
                break;
            }
        }
        c += 1;
    }
    c
}

/// Skips whitespace. Compact input pays for one byte test only.
#[inline(always)]
unsafe fn skip_space(c: isize, end: isize) -> isize {
    if c >= end || !is_space(rd(c)) {
        return c;
    }
    skip_space_run(c + 1, end)
}

/// Finds the first byte that is `"`, `\` or a control character, or `end`.
/// With `STRICT`, a byte of 0x80 or more also stops the scan.
#[inline(always)]
unsafe fn scan<const STRICT: bool>(c0: isize, end: isize) -> isize {
    let mut c = c0;
    while end - c >= 16 {
        let mask = simd::special_mask::<STRICT>(c);
        if mask != 0 {
            return c + mask.trailing_zeros() as isize;
        }
        c += 16;
    }
    while c < end {
        let b = rd(c);
        if b == 34 || b == 92 || b < 32 {
            break;
        }
        if STRICT && b >= 128 {
            break;
        }
        c += 1;
    }
    c
}

// ---- strings ----

/// Makes a `str` from `n` ASCII bytes.
#[inline(always)]
unsafe fn ascii_string(src: isize, n: isize) -> isize {
    let s = ffi::PyUnicode_New(n, 127) as isize;
    if s != 0 && n != 0 {
        ptr::copy_nonoverlapping(src as *const u8, (s + STR_ASCII_DATA) as *mut u8, n as usize);
    }
    s
}

/// Reads the four hex digits after `\u`. `c` is the address of the backslash.
/// Returns -1 for an invalid digit and -2 for truncated input.
#[inline(always)]
unsafe fn hex4(c: isize, end: isize) -> isize {
    if c + 6 > end {
        // An invalid byte that is present has precedence over a missing byte.
        let mut result = 0;
        for i in 2..6 {
            if c + i >= end {
                return -2;
            }
            let digit = HEX[rd(c + i) as usize] as isize;
            if digit >= 16 {
                return -1;
            }
            result = (result << 4) | digit;
        }
        return result;
    }
    let a = HEX[rd(c + 2) as usize] as isize;
    let b = HEX[rd(c + 3) as usize] as isize;
    let d = HEX[rd(c + 4) as usize] as isize;
    let e = HEX[rd(c + 5) as usize] as isize;
    if (a | b | d | e) & 0xF0 != 0 {
        return -1;
    }
    (a << 12) | (b << 8) | (d << 4) | e
}

/// Writes the code point as UTF-8. Returns the address after it.
#[inline(always)]
unsafe fn put_utf8(out0: isize, cp: isize) -> isize {
    let out = out0 as *mut u8;
    if cp < 0x80 {
        *out = cp as u8;
        return out0 + 1;
    }
    if cp < 0x800 {
        *out = (0xC0 | (cp >> 6)) as u8;
        *out.add(1) = (0x80 | (cp & 0x3F)) as u8;
        return out0 + 2;
    }
    if cp < 0x10000 {
        *out = (0xE0 | (cp >> 12)) as u8;
        *out.add(1) = (0x80 | ((cp >> 6) & 0x3F)) as u8;
        *out.add(2) = (0x80 | (cp & 0x3F)) as u8;
        return out0 + 3;
    }
    *out = (0xF0 | (cp >> 18)) as u8;
    *out.add(1) = (0x80 | ((cp >> 12) & 0x3F)) as u8;
    *out.add(2) = (0x80 | ((cp >> 6) & 0x3F)) as u8;
    *out.add(3) = (0x80 | (cp & 0x3F)) as u8;
    out0 + 4
}

/// Makes a `str` from UTF-8. `quote` is the error position for invalid bytes.
#[inline(always)]
unsafe fn decode_utf8(p: &mut Parser, src: isize, n: isize, quote: isize) -> isize {
    let s = utf8_string(p, src, n);
    if s == 0 {
        return fail(p, ERR_UTF8, quote);
    }
    s
}

/// Makes a `str` from UTF-8 with the rules of RFC 3629: no overlong form, no
/// surrogate, nothing after U+10FFFF.
///
/// One pass decodes into a UCS-2 scratch. Then the function narrows or copies
/// the scratch into a `str` of the correct kind. A string with a 4-byte
/// sequence goes through a second pass, `utf8_string_ucs4`. Returns 0 for
/// invalid input, with no error set.
#[inline(never)]
unsafe fn utf8_string(p: &mut Parser, src: isize, n: isize) -> isize {
    if p.wide_cap < 2 * n + 16 {
        let fresh = realloc(p.wide as *mut c_void, (2 * n + 16) as usize) as isize;
        if fresh == 0 {
            return 0;
        }
        p.wide = fresh;
        p.wide_cap = 2 * n + 16;
    }
    let out = p.wide as *mut u16;
    let mut i: isize = 0;
    let mut j: isize = 0;
    // The OR of each decoded character that is not ASCII.
    let mut widest: u16 = 0;
    let mut four = false;
    while i < n {
        let b = rd(src + i);
        if b < 0x80 {
            // Eight ASCII bytes become eight characters in one step.
            if n - i >= 8 && (rd64(src + i) & 0x8080_8080_8080_8080) == 0 {
                simd::widen8(src + i, out.offset(j));
                i += 8;
                j += 8;
                continue;
            }
            *out.offset(j) = u16::from(b);
            i += 1;
            j += 1;
            continue;
        }
        if b < 0xE0 {
            if b < 0xC2 || i + 1 >= n {
                return 0;
            }
            let b1 = rd(src + i + 1);
            if (b1 & 0xC0) != 0x80 {
                return 0;
            }
            let cp = (u16::from(b & 0x1F) << 6) | u16::from(b1 & 0x3F);
            *out.offset(j) = cp;
            widest |= cp;
            i += 2;
            j += 1;
            continue;
        }
        if b < 0xF0 {
            if i + 2 >= n {
                return 0;
            }
            let b1 = rd(src + i + 1);
            let b2 = rd(src + i + 2);
            if (b1 & 0xC0) != 0x80 || (b2 & 0xC0) != 0x80 {
                return 0;
            }
            if b == 0xE0 && b1 < 0xA0 {
                return 0;
            }
            if b == 0xED && b1 >= 0xA0 {
                return 0;
            }
            let mut cp = (u16::from(b & 0x0F) << 12) | (u16::from(b1 & 0x3F) << 6) | u16::from(b2 & 0x3F);
            *out.offset(j) = cp;
            widest |= cp;
            i += 3;
            j += 1;
            // Text in a 3-byte script (CJK, Devanagari) continues with more of
            // the same. This loop decodes such a run without the full dispatch.
            // The leads E1..EC and EE..EF have no special rule for the second byte.
            while i + 3 <= n {
                let lb = rd(src + i);
                let l1 = rd(src + i + 1);
                let l2 = rd(src + i + 2);
                if lb.wrapping_sub(0xE1) >= 0x0C && lb.wrapping_sub(0xEE) >= 0x02 {
                    break;
                }
                if (l1 & 0xC0) != 0x80 || (l2 & 0xC0) != 0x80 {
                    break;
                }
                cp = (u16::from(lb & 0x0F) << 12) | (u16::from(l1 & 0x3F) << 6) | u16::from(l2 & 0x3F);
                *out.offset(j) = cp;
                i += 3;
                j += 1;
            }
            widest |= 0x800;
            continue;
        }
        if b >= 0xF5 || i + 3 >= n {
            return 0;
        }
        let c1 = rd(src + i + 1);
        if (c1 & 0xC0) != 0x80 || (rd(src + i + 2) & 0xC0) != 0x80 || (rd(src + i + 3) & 0xC0) != 0x80 {
            return 0;
        }
        if b == 0xF0 && c1 < 0x90 {
            return 0;
        }
        if b == 0xF4 && c1 >= 0x90 {
            return 0;
        }
        four = true;
        *out.offset(j) = 0xFFFF;
        i += 4;
        j += 1;
    }
    if four {
        return utf8_string_ucs4(src, n, j);
    }
    if widest < 0x80 {
        return ascii_string(src, n);
    }
    if widest < 0x100 {
        // Latin-1: each character becomes one byte.
        let s = ffi::PyUnicode_New(j, 255) as isize;
        if s == 0 {
            return 0;
        }
        let dst = (s + STR_COMPACT_DATA) as *mut u8;
        let mut k: isize = 0;
        while k + 8 <= j {
            simd::narrow8(out.offset(k), dst.offset(k));
            k += 8;
        }
        while k < j {
            *dst.offset(k) = *out.offset(k) as u8;
            k += 1;
        }
        return s;
    }
    let s = ffi::PyUnicode_New(j, 65535) as isize;
    if s == 0 {
        return 0;
    }
    ptr::copy_nonoverlapping(out as *const u8, (s + STR_COMPACT_DATA) as *mut u8, (2 * j) as usize);
    s
}

/// Fills a UCS-4 `str` of `chars` characters. The caller has validated the
/// UTF-8 and found a character after U+FFFF.
#[inline(never)]
unsafe fn utf8_string_ucs4(src: isize, n: isize, chars: isize) -> isize {
    let s = ffi::PyUnicode_New(chars, 0x10FFFF) as isize;
    if s == 0 {
        return 0;
    }
    let out = (s + STR_COMPACT_DATA) as *mut u32;
    let mut j: isize = 0;
    let mut i: isize = 0;
    while i < n {
        let b = rd(src + i);
        if b < 0x80 {
            *out.offset(j) = u32::from(b);
            i += 1;
        } else if b < 0xE0 {
            *out.offset(j) = (u32::from(b & 0x1F) << 6) | u32::from(rd(src + i + 1) & 0x3F);
            i += 2;
        } else if b < 0xF0 {
            *out.offset(j) = (u32::from(b & 0x0F) << 12)
                | (u32::from(rd(src + i + 1) & 0x3F) << 6)
                | u32::from(rd(src + i + 2) & 0x3F);
            i += 3;
        } else {
            *out.offset(j) = (u32::from(b & 0x07) << 18)
                | (u32::from(rd(src + i + 1) & 0x3F) << 12)
                | (u32::from(rd(src + i + 2) & 0x3F) << 6)
                | u32::from(rd(src + i + 3) & 0x3F);
            i += 4;
        }
        j += 1;
    }
    s
}

/// Parses a string that has an escape, or that the fast paths refused.
///
/// `start` is the first byte after the opening quote. `c0` is the first byte
/// that is not yet examined. The function decodes the escapes into the scratch
/// and makes the `str` from it.
#[inline(never)]
unsafe fn string_slow(p: &mut Parser, start: isize, c0: isize) -> isize {
    let end = p.end;
    let mut c = c0;
    if p.scratch_cap < end - start {
        let fresh = realloc(p.scratch as *mut c_void, (end - start) as usize) as isize;
        if fresh == 0 {
            return fail(p, ERR_MEMORY, start);
        }
        p.scratch = fresh;
        p.scratch_cap = end - start;
    }
    let mut out = p.scratch;
    ptr::copy_nonoverlapping(start as *const u8, out as *mut u8, (c - start) as usize);
    out += c - start;
    loop {
        if c >= end {
            return fail(p, ERR_EOF, end);
        }
        let b = rd(c);
        if b == 34 {
            c += 1;
            break;
        }
        if b == 92 {
            if c + 1 >= end {
                return fail(p, ERR_EOF, end);
            }
            let e = ESCAPES[rd(c + 1) as usize];
            if e > 1 {
                *(out as *mut u8) = e;
                out += 1;
                c += 2;
            } else if e == 1 {
                let mut cp = hex4(c, end);
                if cp == -2 {
                    return fail(p, ERR_EOF, end);
                }
                if cp == -1 {
                    return fail(p, ERR_ESCAPE, c);
                }
                if (0xD800..=0xDBFF).contains(&cp) {
                    // A high surrogate: the low one must follow as `\uXXXX`.
                    if c + 8 > end {
                        let prefix = c + 6 >= end || (rd(c + 6) == 92 && c + 7 >= end);
                        return if prefix { fail(p, ERR_EOF, end) } else { fail(p, ERR_SURROGATE, c) };
                    }
                    if rd(c + 6) != 92 || rd(c + 7) != 117 {
                        return fail(p, ERR_SURROGATE, c);
                    }
                    let low = hex4(c + 6, end);
                    if low == -2 {
                        return fail(p, ERR_EOF, end);
                    }
                    if !(0xDC00..=0xDFFF).contains(&low) {
                        return fail(p, ERR_LOW_SURROGATE, c);
                    }
                    cp = 0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00);
                    c += 12;
                } else if (0xDC00..=0xDFFF).contains(&cp) {
                    return fail(p, ERR_LONE_SURROGATE, c);
                } else {
                    c += 6;
                }
                out = put_utf8(out, cp);
            } else {
                return fail(p, ERR_ESCAPE, c);
            }
            continue;
        }
        if b < 32 {
            return fail(p, ERR_CONTROL, c);
        }
        // Copy the bytes up to the next quote, backslash or control character.
        let run = scan::<false>(c, end);
        ptr::copy_nonoverlapping(c as *const u8, out as *mut u8, (run - c) as usize);
        out += run - c;
        c = run;
    }
    let s = decode_utf8(p, p.scratch, out - p.scratch, start - 1);
    if s != 0 {
        p.cur = c;
    }
    s
}

/// Makes the string that starts at `start`. `special0` is the result of the
/// strict scan from `start`.
#[inline(always)]
unsafe fn string_from(p: &mut Parser, start: isize, special0: isize) -> isize {
    let end = p.end;
    let mut special = special0;
    // ASCII with no escape: one copy.
    if special < end && rd(special) == 34 {
        p.cur = special + 1;
        return ascii_string(start, special - start);
    }
    // UTF-8 with no escape: decode from the input.
    if special < end && rd(special) >= 128 {
        let close = scan::<false>(special, end);
        if close < end && rd(close) == 34 {
            let s = decode_utf8(p, start, close - start, start - 1);
            if s != 0 {
                p.cur = close + 1;
            }
            return s;
        }
        special = close;
    }
    string_slow(p, start, special)
}

/// Parses the string at the cursor. The cursor is on the opening quote.
#[inline(always)]
unsafe fn parse_string(p: &mut Parser) -> isize {
    let start = p.cur + 1;
    string_from(p, start, scan::<true>(start, p.end))
}

/// Hashes the bytes of a key. `key_hash` of decoder_api.c gives the same value.
#[inline(always)]
unsafe fn key_hash(s0: isize, n0: isize) -> u64 {
    let mut s = s0;
    let mut n = n0;
    let mut h = 0x9E37_79B9_7F4A_7C15u64 ^ n as u64;
    while n >= 8 {
        let w = rd64(s);
        h = (h ^ w).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 29;
        s += 8;
        n -= 8;
    }
    if n > 0 {
        let mut w: u64 = 0;
        for i in 0..n {
            w |= u64::from(rd(s + i)) << (8 * i);
        }
        h = (h ^ u64::from_le(w)).wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        h ^= h >> 29;
    }
    h ^ (h >> 32)
}

/// Compares a cached ASCII `str` with `n` input bytes.
#[inline(always)]
unsafe fn key_matches(cached: isize, start: isize, n: isize) -> bool {
    if cached == 0 {
        return false;
    }
    if word(cached, STR_LENGTH) != n {
        return false;
    }
    let data = cached + STR_ASCII_DATA;
    if (8..=16).contains(&n) {
        // The two words are inside the key. They overlap for lengths 8 to 15.
        if rd64(data) != rd64(start) {
            return false;
        }
        return rd64(data + n - 8) == rd64(start + n - 8);
    }
    memcmp(data as *const c_void, start as *const c_void, n as usize) == 0
}

/// Parses an object key. Returns a `str` that the key cache shares when the
/// key is ASCII, has no escape and is not longer than `KEY_MAX`.
unsafe fn parse_key(p: &mut Parser) -> isize {
    let start = p.cur + 1;
    let end = p.end;
    let special = scan::<true>(start, end);
    let n = special - start;
    if special >= end || rd(special) != 34 || n > KEY_MAX {
        return string_from(p, start, special);
    }
    let ctx = &mut *p.ctx;
    // Prediction: try the key that followed the last key the last time.
    if ctx.last_slot >= 0 {
        let index = *ctx.next_slot.get_unchecked(ctx.last_slot as usize);
        let cached = *ctx.key_cache.get_unchecked(index as usize);
        if key_matches(cached, start, n) {
            ctx.last_slot = index;
            p.cur = special + 1;
            incref(cached);
            return cached;
        }
    }
    let index = (key_hash(start, n) & (SLOTS as u64 - 1)) as isize;
    let mut cached = *ctx.key_cache.get_unchecked(index as usize);
    if key_matches(cached, start, n) {
        incref(cached);
    } else {
        cached = ascii_string(start, n);
        if cached == 0 {
            return 0;
        }
        let old = *ctx.key_cache.get_unchecked(index as usize);
        incref(cached);
        *ctx.key_cache.get_unchecked_mut(index as usize) = cached;
        if old != 0 {
            decref(old);
        }
    }
    if ctx.last_slot >= 0 {
        *ctx.next_slot.get_unchecked_mut(ctx.last_slot as usize) = index;
    }
    ctx.last_slot = index;
    p.cur = special + 1;
    cached
}

// ---- numbers ----

/// Gives the value of eight ASCII digits. `v0` has the first digit in the low byte.
#[inline(always)]
fn eight_digits_value(v0: u64) -> u64 {
    let mut v = v0.wrapping_sub(0x3030_3030_3030_3030);
    v = v.wrapping_mul(10).wrapping_add(v >> 8);
    v = ((v & 0x0000_00FF_0000_00FF).wrapping_mul(100 + (1_000_000u64 << 32)))
        .wrapping_add(((v >> 16) & 0x0000_00FF_0000_00FF).wrapping_mul(1 + (10_000u64 << 32)))
        >> 32;
    v & 0xFFFF_FFFF
}

#[inline(always)]
fn is_eight_digits(v: u64) -> bool {
    ((v & 0xF0F0_F0F0_F0F0_F0F0) | ((v.wrapping_add(0x0606_0606_0606_0606) & 0xF0F0_F0F0_F0F0_F0F0) >> 4))
        == 0x3333_3333_3333_3333
}

/// Gives the value of `n0` digits at `c0`. The value wraps after 19 digits.
#[inline(always)]
unsafe fn digits_value(c0: isize, n0: isize) -> u64 {
    let mut c = c0;
    let mut n = n0;
    let mut value: u64 = 0;
    while n >= 8 {
        value = value.wrapping_mul(100_000_000).wrapping_add(eight_digits_value(rd64_le(c)));
        c += 8;
        n -= 8;
    }
    while n > 0 {
        value = value.wrapping_mul(10).wrapping_add(u64::from(rd(c).wrapping_sub(48)));
        c += 1;
        n -= 1;
    }
    value
}

/// Finds the first byte at or after `c0` that is not a digit.
#[inline(always)]
unsafe fn scan_digits(c0: isize, end: isize) -> isize {
    let mut c = c0;
    while end - c >= 8 && is_eight_digits(rd64_le(c)) {
        c += 8;
    }
    while c < end && is_digit(rd(c)) {
        c += 1;
    }
    c
}

/// Rounds a subnormal result of Eisel-Lemire. The function is not inline, so
/// its work stays off the path of a normal float.
#[inline(never)]
fn eisel_subnormal(m0: u64, power2: isize) -> u64 {
    if -power2 + 1 >= 64 {
        return 0;
    }
    let mut m = m0 >> (-power2 + 1);
    m += m & 1;
    m >>= 1;
    let exponent = u64::from(m >= (1u64 << 52));
    m | (exponent << 52)
}

/// The Eisel-Lemire conversion of `mantissa * 10^exponent` to the bits of a
/// double. Returns `None` only for an infinite result.
#[inline(always)]
unsafe fn eisel_lemire(powers: *const u64, mantissa: u64, exponent: isize) -> Option<u64> {
    if mantissa == 0 || exponent < -342 {
        return Some(0);
    }
    if exponent > 308 {
        return None;
    }
    let lz = mantissa.leading_zeros() as isize;
    let w = mantissa << lz;
    let base = (exponent + 342) * 2;
    let product = u128::from(w) * u128::from(*powers.offset(base));
    let mut high = (product >> 64) as u64;
    let mut low = product as u64;
    if (high & 0x1FF) == 0x1FF {
        let second_high = ((u128::from(w) * u128::from(*powers.offset(base + 1))) >> 64) as u64;
        low = low.wrapping_add(second_high);
        if second_high > low {
            high = high.wrapping_add(1);
        }
    }
    let upper_bit = (high >> 63) as isize;
    let shift = upper_bit + 64 - 52 - 3;
    let mut m = high >> shift;
    let mut power2 = (((152_170 + 65_536) * exponent) >> 16) + 63 + upper_bit - lz + 1023;
    if unlikely(power2 <= 0) {
        return Some(eisel_subnormal(m, power2));
    }
    // A product that is exactly halfway rounds to even.
    if unlikely(low <= 1) && (-4..=23).contains(&exponent) && (m & 3) == 1 && (m << shift) == high {
        m &= !1u64;
    }
    m += m & 1;
    m >>= 1;
    if unlikely(m >= (2u64 << 52)) {
        m = 1u64 << 52;
        power2 += 1;
    }
    m &= !(1u64 << 52);
    if power2 >= 0x7FF {
        return None;
    }
    Some(m | ((power2 as u64) << 52))
}

/// Converts the number text with CPython's `strtod`. This is the path for a
/// number that the other conversions cannot round correctly.
#[inline(never)]
unsafe fn float_from_text(p: &mut Parser, start: isize, stop: isize) -> isize {
    let n = stop - start;
    let mut buffer = MaybeUninit::<[u8; 64]>::uninit();
    let mut text = buffer.as_mut_ptr() as *mut u8;
    let mut heap: *mut u8 = ptr::null_mut();
    if n >= 64 {
        heap = malloc((n + 1) as usize) as *mut u8;
        if heap.is_null() {
            return fail(p, ERR_MEMORY, start);
        }
        text = heap;
    }
    // `strtod` needs a NUL after the number.
    ptr::copy_nonoverlapping(start as *const u8, text, n as usize);
    *text.offset(n) = 0;
    let mut tail = MaybeUninit::<*mut c_char>::uninit();
    let value = ffi::PyOS_string_to_double(text as *const c_char, tail.as_mut_ptr(), ptr::null_mut());
    if !heap.is_null() {
        free(heap as *mut c_void);
    }
    if value == -1.0 && !ffi::PyErr_Occurred().is_null() {
        return 0;
    }
    if (value.to_bits() & 0x7FF0_0000_0000_0000) == 0x7FF0_0000_0000_0000 {
        return fail(p, ERR_INF, start);
    }
    ffi::PyFloat_FromDouble(value) as isize
}

/// Makes an `int`. An integer that does not fit in 64 bits becomes a float.
#[inline(always)]
unsafe fn make_int(negative: bool, mantissa: u64, p: &mut Parser, start: isize, c: isize) -> isize {
    if !negative {
        // Up to 30 bits: the single-digit fast path of the signed constructor.
        // Wider: the unsigned constructor builds the digits with less work.
        if mantissa < (1u64 << 30) {
            return ffi::PyLong_FromLongLong(mantissa as i64) as isize;
        }
        return ffi::PyLong_FromUnsignedLongLong(mantissa) as isize;
    }
    if mantissa < (1u64 << 63) {
        return ffi::PyLong_FromLongLong(-(mantissa as i64)) as isize;
    }
    if mantissa == (1u64 << 63) {
        return ffi::PyLong_FromLongLong(i64::MIN) as isize;
    }
    float_from_text(p, start, c)
}

/// Makes a `float` with Eisel-Lemire, or with `strtod` when that gives no
/// result. The function is not inline, so its checks and register demand stay
/// off the integer and Clinger paths.
#[inline(never)]
unsafe fn make_float_general(
    negative: bool,
    mantissa: u64,
    exponent: isize,
    p: &mut Parser,
    start: isize,
    c: isize,
) -> isize {
    if let Some(bits) = eisel_lemire((*p.ctx).powers, mantissa, exponent) {
        let value = f64::from_bits(bits);
        return ffi::PyFloat_FromDouble(if negative { -value } else { value }) as isize;
    }
    float_from_text(p, start, c)
}

/// Makes a `float` from `mantissa * 10^exponent`.
#[inline(always)]
unsafe fn make_float(negative: bool, mantissa: u64, exponent: isize, p: &mut Parser, start: isize, c: isize) -> isize {
    // Clinger's exact path: the mantissa and the power of ten are exact doubles.
    if mantissa <= (1u64 << 53) && (-22..=22).contains(&exponent) {
        let mut value = mantissa as i64 as f64;
        if exponent < 0 {
            value /= *EXACT10.get_unchecked(-exponent as usize);
        } else {
            value *= *EXACT10.get_unchecked(exponent as usize);
        }
        return ffi::PyFloat_FromDouble(if negative { -value } else { value }) as isize;
    }
    make_float_general(negative, mantissa, exponent, p, start, c)
}

/// Parses a number of any length: scan first, then convert. `parse_number_at`
/// calls it for a number with 20 or more digits.
#[inline(never)]
unsafe fn parse_number_slow(p: &mut Parser) -> isize {
    let start = p.cur;
    let mut c = start;
    let end = p.end;
    let negative = rd(c) == 45;
    if negative {
        c += 1;
    }
    let mut int_start = c;
    if rd(c) == 48 {
        c += 1;
    } else {
        c = scan_digits(c + 1, end);
    }
    let int_end = c;
    let mut frac_start = c;
    let mut frac_end = c;
    let mut is_float = false;
    let mut exponent: isize = 0;
    if rd(c) == 46 {
        is_float = true;
        c += 1;
        if !is_digit(rd(c)) {
            return fail(p, if c < end { ERR_NUMBER } else { ERR_EOF }, c);
        }
        frac_start = c;
        c = scan_digits(c + 1, end);
        frac_end = c;
    }
    let mut b = rd(c);
    if b == 101 || b == 69 {
        is_float = true;
        c += 1;
        let mut sign: isize = 1;
        b = rd(c);
        if b == 43 || b == 45 {
            sign = if b == 45 { -1 } else { 1 };
            c += 1;
            b = rd(c);
        }
        if !is_digit(b) {
            return fail(p, if c < end { ERR_NUMBER } else { ERR_EOF }, c);
        }
        let mut e: isize = 0;
        while is_digit(b) {
            if e < 100_000 {
                e = e * 10 + (b - 48) as isize;
            }
            c += 1;
            b = rd(c);
        }
        exponent = sign * e;
    }
    p.cur = c;
    let mut int_digits = int_end - int_start;
    let mut frac_digits = frac_end - frac_start;
    if int_digits + frac_digits > 19 {
        // Zeros at the two ends do not count as significant digits.
        while frac_digits > 0 && rd(frac_end - 1) == 48 {
            frac_end -= 1;
            frac_digits -= 1;
        }
        while int_digits > 1 && rd(int_start) == 48 {
            int_start += 1;
            int_digits -= 1;
        }
    }
    let mut mantissa: u64;
    if int_digits + frac_digits <= 19 {
        mantissa = digits_value(int_start, int_digits);
        if frac_digits > 0 {
            mantissa = mantissa
                .wrapping_mul(*POW10.get_unchecked(frac_digits as usize))
                .wrapping_add(digits_value(frac_start, frac_digits));
        }
        exponent -= frac_digits;
    } else if !is_float && int_digits == 20 {
        // A 20-digit integer can fit in a u64.
        mantissa = digits_value(int_start, 19);
        let last = u64::from(rd(int_start + 19) - 48);
        if mantissa > (u64::MAX - last) / 10 {
            return float_from_text(p, start, c);
        }
        mantissa = mantissa * 10 + last;
    } else {
        return float_from_text(p, start, c);
    }
    if !is_float {
        return make_int(negative, mantissa, p, start, c);
    }
    make_float(negative, mantissa, exponent, p, start, c)
}

/// Adds the digits `c[1..=18]` to `m`. Returns the number of bytes consumed
/// from `c`, or 20 when a 20th digit follows.
#[inline(always)]
unsafe fn digit_chain(c: isize, m: &mut u64) -> isize {
    // One unrolled step for each digit. The NUL at the end of the input stops
    // the chain.
    macro_rules! steps {
        ($($i:literal)*) => {$(
            let b = rd(c + $i);
            if !is_digit(b) {
                return $i;
            }
            *m = m.wrapping_mul(10).wrapping_add(u64::from(b - 48));
        )*};
    }
    steps!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18);
    if is_digit(rd(c + 19)) {
        return 20;
    }
    19
}

/// Parses the number at `start`. Returns the value and the address after it.
///
/// With `ARRAY_NUMBER`, the function reads fractions eight digits at a time
/// and does not write the cursor to the parser. Without it, the function is the
/// compact path for a scalar and for a number in an object, and sets `p.cur`.
#[inline(always)]
unsafe fn parse_number_at<const ARRAY_NUMBER: bool>(p: &mut Parser, start: isize) -> (isize, isize) {
    let mut c = start;
    let negative = rd(c) == 45;
    if negative {
        c += 1;
    }
    let mut mantissa: u64 = 0;
    let int_digits: isize;
    let mut frac_digits: isize = 0;
    let mut exponent: isize = 0;
    let mut b = rd(c);
    if b == 48 {
        if is_digit(rd(c + 1)) {
            return (fail(p, ERR_LEADING_ZERO, start), start);
        }
        int_digits = 1;
        c += 1;
    } else {
        if !is_digit(b) {
            let at_end = c >= p.end;
            let code = if negative {
                ERR_SIGN
            } else if at_end {
                ERR_EOF
            } else {
                ERR_VALUE
            };
            return (fail(p, code, if at_end { p.end } else { start }), start);
        }
        mantissa = u64::from(b - 48);
        let n = digit_chain(c, &mut mantissa);
        if n == 20 {
            p.cur = start;
            let value = parse_number_slow(p);
            return (value, p.cur);
        }
        int_digits = n;
        c += n;
    }
    b = rd(c);
    // An integer returns here, before all float work.
    if b != 46 && (b | 0x20) != 101 {
        if !ARRAY_NUMBER {
            p.cur = c;
        }
        return (make_int(negative, mantissa, p, start, c), c);
    }
    if b == 46 {
        c += 1;
        b = rd(c);
        if !is_digit(b) {
            return (fail(p, if c < p.end { ERR_NUMBER } else { ERR_EOF }, c), start);
        }
        mantissa = mantissa.wrapping_mul(10).wrapping_add(u64::from(b - 48));
        // The word is read only when all eight bytes are inside the input.
        if ARRAY_NUMBER && p.end - c >= 9 {
            let word = rd64_le(c + 1);
            if is_eight_digits(word) {
                mantissa = mantissa.wrapping_mul(100_000_000).wrapping_add(eight_digits_value(word));
                c += 8;
                frac_digits = 8;
            }
        }
        let n = digit_chain(c, &mut mantissa);
        if n == 20 {
            p.cur = start;
            let value = parse_number_slow(p);
            return (value, p.cur);
        }
        frac_digits += n;
        c += n;
    }
    if int_digits + frac_digits > 19 {
        p.cur = start;
        let value = parse_number_slow(p);
        return (value, p.cur);
    }
    b = rd(c);
    if b == 101 || b == 69 {
        c += 1;
        let mut sign: isize = 1;
        b = rd(c);
        if b == 43 || b == 45 {
            sign = if b == 45 { -1 } else { 1 };
            c += 1;
            b = rd(c);
        }
        if !is_digit(b) {
            return (fail(p, if c < p.end { ERR_NUMBER } else { ERR_EOF }, c), start);
        }
        let mut e: isize = 0;
        while is_digit(b) {
            if e < 100_000 {
                e = e * 10 + (b - 48) as isize;
            }
            c += 1;
            b = rd(c);
        }
        exponent = sign * e;
    }
    exponent -= frac_digits;
    if !ARRAY_NUMBER {
        p.cur = c;
    }
    (make_float(negative, mantissa, exponent, p, start, c), c)
}

/// Parses the number at the cursor and moves the cursor after it.
unsafe fn parse_number(p: &mut Parser) -> isize {
    parse_number_at::<false>(p, p.cur).0
}

// ---- containers ----

/// Doubles the stack. The first block is on the C stack and is not freed.
#[inline(never)]
unsafe fn grow_stack(p: &mut Parser) -> bool {
    let cap = p.stack_cap * 2;
    let fresh = malloc((cap * 8) as usize) as *mut isize;
    if fresh.is_null() {
        return false;
    }
    ptr::copy_nonoverlapping(p.stack, fresh, p.stack_len as usize);
    if p.stack != p.stack_inline {
        free(p.stack as *mut c_void);
    }
    p.stack = fresh;
    p.stack_cap = cap;
    true
}

/// Moves the reference `value` to the stack. On failure the function releases it.
#[inline(always)]
unsafe fn push(p: &mut Parser, value: isize) -> bool {
    if p.stack_len == p.stack_cap && !grow_stack(p) {
        decref(value);
        p.err = ERR_MEMORY;
        return false;
    }
    *p.stack.offset(p.stack_len) = value;
    p.stack_len += 1;
    true
}

/// Parses the array at the cursor. With `TYPED`, `item` is the plan of each item.
///
/// The items go to the stack. The list is made once, at its final size.
unsafe fn parse_array<const TYPED: bool>(p: &mut Parser, item: isize) -> isize {
    let end = p.end;
    p.depth += 1;
    if p.depth > MAX_DEPTH {
        return fail(p, ERR_DEPTH, p.cur);
    }
    let mut c = skip_space(p.cur + 1, end);
    if c < end && rd(c) == 93 {
        p.cur = c + 1;
        p.depth -= 1;
        return ffi::PyList_New(0) as isize;
    }
    let base = p.stack_len;
    loop {
        if c >= end {
            return fail(p, ERR_EOF, end);
        }
        let value: isize;
        let stop: isize;
        let first = rd(c);
        if TYPED {
            p.cur = c;
            value = parse_typed(p, item);
            stop = p.cur;
        } else if first == 45 || is_digit(first) {
            // The cursor of a number stays in a register, not in the parser.
            (value, stop) = parse_number_at::<true>(p, c);
        } else {
            p.cur = c;
            value = parse_at(p, c);
            stop = p.cur;
        }
        if value == 0 || !push(p, value) {
            return 0;
        }
        c = skip_space(stop, end);
        if c >= end {
            return fail(p, ERR_EOF, end);
        }
        let b = rd(c);
        if b == 44 {
            let comma = c;
            c = skip_space(c + 1, end);
            if c < end && rd(c) == 93 {
                return fail(p, ERR_COMMA, comma);
            }
            continue;
        }
        if b == 93 {
            break;
        }
        return fail(p, ERR_SEPARATOR, c);
    }
    let count = p.stack_len - base;
    let lst = ffi::PyList_New(count) as isize;
    if lst == 0 {
        return 0;
    }
    let items = word(lst, LIST_ITEMS);
    let source = p.stack.offset(base);
    if count <= 4 {
        // No libc call for the small lists that are common in nested arrays.
        // Two 16-byte moves that can overlap copy two, three or four items.
        if count >= 2 {
            let first = (source as *const [isize; 2]).read_unaligned();
            let last = (source.offset(count - 2) as *const [isize; 2]).read_unaligned();
            (items as *mut [isize; 2]).write_unaligned(first);
            ((items + (count - 2) * 8) as *mut [isize; 2]).write_unaligned(last);
        } else if count == 1 {
            *(items as *mut isize) = *source;
        }
    } else {
        ptr::copy_nonoverlapping(source, items as *mut isize, count as usize);
    }
    p.stack_len = base;
    p.cur = c + 1;
    p.depth -= 1;
    lst
}

/// Parses the object at the cursor into a `dict`. With `TYPED`, `item` is the
/// plan of each value.
unsafe fn parse_object<const TYPED: bool>(p: &mut Parser, item: isize) -> isize {
    let end = p.end;
    p.depth += 1;
    if p.depth > MAX_DEPTH {
        return fail(p, ERR_DEPTH, p.cur);
    }
    let mut c = skip_space(p.cur + 1, end);
    let dict = ffi::PyDict_New() as isize;
    if dict == 0 {
        return 0;
    }
    if c < end && rd(c) == 125 {
        p.cur = c + 1;
        p.depth -= 1;
        return dict;
    }
    // Each `break` leaves the loop with an error. The dict is then released.
    loop {
        if c >= end {
            fail(p, ERR_EOF, end);
            break;
        }
        if rd(c) != 34 {
            fail(p, ERR_KEY, c);
            break;
        }
        p.cur = c;
        let key = parse_key(p);
        if key == 0 {
            break;
        }
        c = skip_space(p.cur, end);
        if c >= end || rd(c) != 58 {
            decref(key);
            if c < end {
                fail(p, ERR_COLON, c);
            } else {
                fail(p, ERR_EOF, end);
            }
            break;
        }
        c = skip_space(c + 1, end);
        p.cur = c;
        if c >= end {
            decref(key);
            fail(p, ERR_EOF, end);
            break;
        }
        let value = if TYPED { parse_typed(p, item) } else { parse_at(p, c) };
        if value == 0 {
            decref(key);
            break;
        }
        let status = ffi::PyDict_SetItem(obj(dict), obj(key), obj(value));
        decref(key);
        decref(value);
        if status < 0 {
            break;
        }
        c = skip_space(p.cur, end);
        if c >= end {
            fail(p, ERR_EOF, end);
            break;
        }
        let b = rd(c);
        if b == 44 {
            let comma = c;
            c = skip_space(c + 1, end);
            if c < end && rd(c) == 125 {
                fail(p, ERR_COMMA, comma);
                break;
            }
            continue;
        }
        if b == 125 {
            p.cur = c + 1;
            p.depth -= 1;
            return dict;
        }
        fail(p, ERR_OBJECT_SEPARATOR, c);
        break;
    }
    decref(dict);
    0
}

/// Parses `true`, `false` or `null`. The first byte is already matched.
/// `w1..w3` are the next bytes, `length` is 4 or 5, `value` is the singleton.
#[inline(always)]
unsafe fn parse_literal(p: &mut Parser, w1: u8, w2: u8, w3: u8, length: isize, value: isize) -> isize {
    let c = p.cur;
    let available = p.end - c;
    if available >= length {
        let mut ok = rd(c + 1) == w1 && rd(c + 2) == w2 && rd(c + 3) == w3;
        if length == 5 {
            ok = ok && rd(c + 4) == 101;
        }
        if ok {
            p.cur = c + length;
            incref(value);
            return value;
        }
    }
    // A prefix of the word at the end of the input is "unexpected end of data".
    let mut i: isize = 1;
    while i < available && i < length {
        let expected = match i {
            1 => w1,
            2 => w2,
            3 => w3,
            _ => 101,
        };
        if rd(c + i) != expected {
            return fail(p, ERR_VALUE, c);
        }
        i += 1;
    }
    if available < length {
        return fail(p, ERR_EOF, p.end);
    }
    fail(p, ERR_VALUE, c)
}

#[inline(always)]
unsafe fn parse_true(p: &mut Parser) -> isize {
    parse_literal(p, b'r', b'u', b'e', 4, (*p.ctx).py_true)
}

#[inline(always)]
unsafe fn parse_false(p: &mut Parser) -> isize {
    parse_literal(p, b'a', b'l', b's', 5, (*p.ctx).py_false)
}

#[inline(always)]
unsafe fn parse_null(p: &mut Parser) -> isize {
    parse_literal(p, b'u', b'l', b'l', 4, (*p.ctx).py_none)
}

/// Parses the value whose first byte is at `c`. `p.cur` is equal to `c`.
/// The container loops call it in place, so no whitespace is skipped again.
#[inline(always)]
unsafe fn parse_at(p: &mut Parser, c: isize) -> isize {
    let b = rd(c);
    if b == 34 {
        return parse_string(p);
    }
    if b == 123 {
        return parse_object::<false>(p, 0);
    }
    if b == 91 {
        return parse_array::<false>(p, 0);
    }
    if b == 116 {
        return parse_true(p);
    }
    if b == 102 {
        return parse_false(p);
    }
    if b == 110 {
        return parse_null(p);
    }
    if b == 45 || is_digit(b) {
        return parse_number(p);
    }
    fail(p, ERR_VALUE, c)
}

/// Skips whitespace, then parses one value of any type.
unsafe fn parse_value(p: &mut Parser) -> isize {
    let c = skip_space(p.cur, p.end);
    p.cur = c;
    if c >= p.end {
        return fail(p, ERR_EOF, p.end);
    }
    parse_at(p, c)
}

// ---- typed traversal ----
// The C code makes the plans and calls the Python hooks.

/// Reads a pointer-size field of a C struct or of a Python object.
#[inline(always)]
unsafe fn word(address: isize, offset: isize) -> isize {
    *((address + offset) as *const isize)
}

/// Reads an `int` field of a C struct.
#[inline(always)]
unsafe fn small_word(address: isize, offset: isize) -> isize {
    *((address + offset) as *const i32) as isize
}

/// Records that the value at `at` does not have the type of `plan`.
/// `is_float` is 1 when the value is a float and the plan is `int`.
#[inline(always)]
fn type_error(p: &mut Parser, plan: isize, at: isize, is_float: isize) -> isize {
    p.err_plan = plan;
    p.err_detail = is_float;
    fail(p, ERR_TYPE, at)
}

/// Compares the ASCII name of a field with `length` input bytes.
#[inline(always)]
unsafe fn field_matches(field: isize, start: isize, length: isize) -> bool {
    let bytes = word(field, FIELD_BYTES);
    bytes != 0
        && word(field, FIELD_LENGTH) == length
        && memcmp(bytes as *const c_void, start as *const c_void, length as usize) == 0
}

/// Parses the object at the cursor into an instance of the dataclass of `plan`.
///
/// A key is matched with the field that is expected next, then with the hash
/// table of the plan. A key with an escape or a non-ASCII byte goes through
/// the `key_index` dict. An unknown key is parsed and dropped.
unsafe fn parse_dataclass(p: &mut Parser, plan: isize) -> isize {
    let end = p.end;
    p.depth += 1;
    if p.depth > MAX_DEPTH {
        return fail(p, ERR_DEPTH, p.cur);
    }
    let mut c = skip_space(p.cur + 1, end);
    let instance = yjson_decoder_alloc(plan);
    if instance == 0 {
        return 0;
    }
    // One bit for each field that the input gave.
    let mut seen_inline = MaybeUninit::<[u64; 8]>::uninit();
    let mut seen = seen_inline.as_mut_ptr() as *mut u64;
    let words = small_word(plan, PLAN_SEEN_WORDS);
    if words > 8 {
        seen = malloc((words * 8) as usize) as *mut u64;
        if seen.is_null() {
            decref(instance);
            return fail(p, ERR_MEMORY, c);
        }
    }
    ptr::write_bytes(seen, 0, words as usize);
    let fields = word(plan, PLAN_FIELDS);
    let count = small_word(plan, PLAN_NFIELDS);
    let table = word(plan, PLAN_TABLE) as *const i32;
    let mask = small_word(plan, PLAN_MASK);
    let mut expected: isize = 0;
    let mut complete = c < end && rd(c) == 125;
    if complete {
        c += 1;
    }
    while !complete {
        if c >= end {
            fail(p, ERR_EOF, end);
            break;
        }
        if rd(c) != 34 {
            fail(p, ERR_KEY, c);
            break;
        }
        let start = c + 1;
        let special = scan::<true>(start, end);
        let mut index: isize = -1;
        if special < end && rd(special) == 34 {
            let length = special - start;
            let next = fields + expected * FIELD_SIZE;
            if count != 0 && field_matches(next, start, length) {
                index = expected;
            } else {
                let hash = key_hash(start, length);
                let mut at = (hash & mask as u64) as isize;
                while *table.offset(at) >= 0 {
                    let candidate = *table.offset(at) as isize;
                    let field = fields + candidate * FIELD_SIZE;
                    if word(field, FIELD_HASH) as u64 == hash && field_matches(field, start, length) {
                        index = candidate;
                        break;
                    }
                    at = (at + 1) & mask;
                }
            }
            p.cur = special + 1;
        } else {
            let key = string_from(p, start, special);
            if key == 0 {
                break;
            }
            let found = ffi::PyDict_GetItemWithError(obj(word(plan, PLAN_KEY_INDEX)), obj(key));
            decref(key);
            if !found.is_null() {
                index = ffi::PyLong_AsLong(found) as isize;
            } else if !ffi::PyErr_Occurred().is_null() {
                break;
            }
        }
        c = skip_space(p.cur, end);
        if c >= end {
            fail(p, ERR_EOF, end);
            break;
        }
        if rd(c) != 58 {
            fail(p, ERR_COLON, c);
            break;
        }
        p.cur = c + 1;
        if index >= 0 {
            let field = fields + index * FIELD_SIZE;
            let value = parse_typed(p, word(field, FIELD_PLAN));
            if value == 0 {
                break;
            }
            let status = yjson_decoder_set_field(instance, field, value);
            decref(value);
            if status < 0 {
                break;
            }
            *seen.offset(index / 64) |= 1u64 << (index % 64);
            expected = if index + 1 < count { index + 1 } else { 0 };
        } else {
            let value = parse_value(p);
            if value == 0 {
                break;
            }
            decref(value);
        }
        c = skip_space(p.cur, end);
        if c >= end {
            fail(p, ERR_EOF, end);
            break;
        }
        let b = rd(c);
        if b == 44 {
            let comma = c;
            c = skip_space(c + 1, end);
            if c < end && rd(c) == 125 {
                fail(p, ERR_COMMA, comma);
                break;
            }
            continue;
        }
        if b == 125 {
            c += 1;
            complete = true;
            break;
        }
        fail(p, ERR_OBJECT_SEPARATOR, c);
        break;
    }
    if complete {
        // Give each field that the input did not have its default.
        for i in 0..count {
            if (*seen.offset(i / 64) & (1u64 << (i % 64))) != 0 {
                continue;
            }
            let field = fields + i * FIELD_SIZE;
            let kind = small_word(field, FIELD_DEFAULT_KIND);
            let value: isize;
            if kind == 1 {
                value = word(field, FIELD_DEFAULT_VALUE);
                incref(value);
            } else if kind == 2 {
                value = ffi::PyObject_CallNoArgs(obj(word(field, FIELD_DEFAULT_VALUE))) as isize;
            } else if kind == 3 {
                continue;
            } else {
                p.err_plan = plan;
                p.err_detail = field;
                fail(p, ERR_MISSING, c - 1);
                complete = false;
                break;
            }
            if value == 0 {
                complete = false;
                break;
            }
            let status = yjson_decoder_set_field(instance, field, value);
            decref(value);
            if status < 0 {
                complete = false;
                break;
            }
        }
        if complete && small_word(plan, PLAN_POST_INIT) != 0 {
            let result = yjson_decoder_post_init(instance);
            if result == 0 {
                complete = false;
            } else {
                decref(result);
            }
        }
    }
    if words > 8 {
        free(seen as *mut c_void);
    }
    if !complete {
        decref(instance);
        return 0;
    }
    p.cur = c;
    p.depth -= 1;
    instance
}

/// Parses one value that must have the type of `plan`. The kinds are the
/// `PLAN_*` values of decoder_api.h.
unsafe fn parse_typed(p: &mut Parser, plan: isize) -> isize {
    let kind = small_word(plan, PLAN_KIND);
    // Any
    if kind == 0 {
        return parse_value(p);
    }
    let c = skip_space(p.cur, p.end);
    p.cur = c;
    if c >= p.end {
        return fail(p, ERR_EOF, p.end);
    }
    let b = rd(c);
    // int and float. A float field accepts an integer and converts it.
    if kind == 1 || kind == 2 {
        if b != 45 && !is_digit(b) {
            return type_error(p, plan, c, 0);
        }
        let value = parse_number(p);
        if value == 0 {
            return 0;
        }
        if yjson_decoder_is_int(value) != 0 {
            if kind == 1 {
                return value;
            }
            let as_double = ffi::PyLong_AsDouble(obj(value));
            decref(value);
            if as_double == -1.0 && !ffi::PyErr_Occurred().is_null() {
                return 0;
            }
            return ffi::PyFloat_FromDouble(as_double) as isize;
        }
        if kind == 2 {
            return value;
        }
        decref(value);
        return type_error(p, plan, c, 1);
    }
    // str
    if kind == 3 {
        if b != 34 {
            return type_error(p, plan, c, 0);
        }
        return parse_string(p);
    }
    // bool
    if kind == 4 {
        if b == 116 {
            return parse_true(p);
        }
        if b == 102 {
            return parse_false(p);
        }
        return type_error(p, plan, c, 0);
    }
    // None and Optional
    if kind == 5 || kind == 6 {
        if b == 110 {
            return parse_null(p);
        }
        if kind == 5 {
            return type_error(p, plan, c, 0);
        }
        return parse_typed(p, word(plan, PLAN_ITEM));
    }
    // list
    if kind == 7 {
        if b != 91 {
            return type_error(p, plan, c, 0);
        }
        return parse_array::<true>(p, word(plan, PLAN_ITEM));
    }
    // dict
    if kind == 8 {
        if b != 123 {
            return type_error(p, plan, c, 0);
        }
        return parse_object::<true>(p, word(plan, PLAN_ITEM));
    }
    // dataclass
    if b != 123 {
        return type_error(p, plan, c, 0);
    }
    parse_dataclass(p, plan)
}

// ---- entry points ----

/// Makes the shared state. Returns its address, or 0 when there is no memory.
#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_init(py_true: isize, py_false: isize, py_none: isize) -> isize {
    let ctx = malloc(size_of::<Ctx>()) as *mut Ctx;
    if ctx.is_null() {
        return 0;
    }
    // The zero bytes are the empty key cache.
    ptr::write_bytes(ctx, 0, 1);
    (*ctx).last_slot = -1;
    (*ctx).py_true = py_true;
    (*ctx).py_false = py_false;
    (*ctx).py_none = py_none;
    (*ctx).powers = yjson_mojo_powers_table();
    ctx as isize
}

/// Releases the cached keys and the shared state.
#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_destroy(address: isize) {
    let ctx = address as *mut Ctx;
    for i in 0..SLOTS {
        let key = (*ctx).key_cache[i];
        if key != 0 {
            decref(key);
        }
    }
    free(ctx as *mut c_void);
}

/// Parses the buffer of `length` bytes at `data`. A NUL byte follows the buffer.
///
/// Returns a new reference. On failure, returns 0 and writes the error code
/// and the byte position to `err_out[0]` and `err_out[1]`. A code of 0 means
/// that a Python exception is set. With `TYPED`, `err_out[2]` and `err_out[3]`
/// get the plan and the detail of a type error or of a missing field.
unsafe fn loads_impl<const TYPED: bool>(ctx: isize, data: isize, length: isize, plan: isize, err_out: isize) -> isize {
    let mut inline_stack = MaybeUninit::<[isize; INLINE_STACK]>::uninit();
    let mut parser = Parser::new(ctx, data, length, inline_stack.as_mut_ptr() as *mut isize);
    let p = &mut parser;
    let mut result: isize = 0;
    if length == 0 {
        fail(p, ERR_EMPTY, data);
    } else if length >= 3 && rd(data) == 0xEF && rd(data + 1) == 0xBB && rd(data + 2) == 0xBF {
        fail(p, ERR_BOM, data);
    } else {
        result = if TYPED && plan != 0 { parse_typed(p, plan) } else { parse_value(p) };
        if result != 0 {
            let c = skip_space(p.cur, p.end);
            if c < p.end {
                decref(result);
                result = 0;
                fail(p, ERR_TRAILING, c);
            }
        }
    }
    // After an error, the stack has the items of each array that was open.
    for i in 0..p.stack_len {
        decref(*p.stack.offset(i));
    }
    if p.stack != p.stack_inline {
        free(p.stack as *mut c_void);
    }
    if p.scratch != 0 {
        free(p.scratch as *mut c_void);
    }
    if p.wide != 0 {
        free(p.wide as *mut c_void);
    }
    let out = err_out as *mut isize;
    *out = p.err;
    *out.add(1) = p.err_at;
    if TYPED {
        *out.add(2) = p.err_plan;
        *out.add(3) = p.err_detail;
    }
    result
}

/// `loads(data)`. `err_out` has space for two words.
#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_loads(ctx: isize, data: isize, length: isize, err_out: isize) -> isize {
    loads_impl::<false>(ctx, data, length, 0, err_out)
}

/// `loads(data, type=...)`. `plan` is the `Plan` of the annotation, or 0 for
/// no type. `err_out` has space for four words.
#[no_mangle]
pub unsafe extern "C" fn yjson_mojo_loads_typed(
    ctx: isize,
    data: isize,
    length: isize,
    plan: isize,
    err_out: isize,
) -> isize {
    loads_impl::<true>(ctx, data, length, plan, err_out)
}
