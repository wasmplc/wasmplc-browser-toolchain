//! py_heap.rs - A PYTHON PROGRAM'S HEAP, read and set in a built module
//! (2026-12-21).
//!
//! MicroPython's heap is not a fixed array any more. The bridge the toolchain
//! generates (wasmplc-toolchain/wasmplc-build/src/py_tasks.rs) keeps three
//! words, `{start, bytes, stack_limit}`: `start` is where the module's static
//! memory ends (the linker's `__heap_base`), `bytes` the heap's size,
//! `stack_limit` MicroPython's recursion limit, in bytes of the program's
//! stack. It exports a function, `wasmplc_py_heap`, whose whole body is the
//! words' address - so a module with its names stripped still says where
//! they are.
//!
//! SETTING THE RECURSION LIMIT is the third word alone (`set_stack_limit`).
//!
//! SETTING THE HEAP is three things that must agree, and nothing else:
//!
//! - the `bytes` word, in place in its data segment;
//! - the exported `__heap_base` global, to `start + bytes`: WAMR gives a
//!   module that never grows its memory exactly that many bytes
//!   (WASM_ENABLE_SHRUNK_MEMORY) - the module's whole memory is then its
//!   static part and its heap;
//! - the memory section's initial pages, to cover `start + bytes`, for a
//!   runtime that does not shrink (V8, and WAMR for a module that grows its
//!   memory, which has no `__heap_base` export - toolchain mod.rs,
//!   `heap_bounds_for`).
//!
//! The toolchain sets it once at build, to the project's size; the
//! engineering server sets it again at stage, to what the controller's pool
//! leaves (server/src/python_heap.rs), never larger than the build's. No
//! other byte of the module changes: the sections are written back as they
//! were, the two that change re-encoded.

/// The function a module with a Python heap exports.
pub const HEAP_EXPORT: &str = "wasmplc_py_heap";

const PAGE: u64 = 65536;

/// A module's Python heap: where it starts, and how many bytes it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PyHeap {
    pub start: u32,
    pub bytes: u32,
    /// MicroPython's recursion limit, bytes of the program's stack.
    pub stack_limit: u32,
}

impl PyHeap {
    /// Where the heap ends: what `__heap_base` is set to.
    pub fn end(&self) -> u64 {
        u64::from(self.start) + u64::from(self.bytes)
    }
}

fn uleb(buf: &[u8], pos: usize) -> Option<(u64, usize)> {
    let (mut n, mut shift, mut at) = (0u64, 0u32, pos);
    loop {
        let b = *buf.get(at)?;
        at += 1;
        if shift < 64 {
            n |= u64::from(b & 0x7f) << shift;
        }
        if b & 0x80 == 0 {
            return Some((n, at));
        }
        shift += 7;
        if shift > 70 {
            return None;
        }
    }
}

fn sleb(buf: &[u8], pos: usize) -> Option<(i64, usize)> {
    let (mut n, mut shift, mut at) = (0i64, 0u32, pos);
    loop {
        let b = *buf.get(at)?;
        at += 1;
        if shift < 64 {
            n |= i64::from(b & 0x7f) << shift;
        }
        shift += 7;
        if b & 0x80 == 0 {
            if shift < 64 && b & 0x40 != 0 {
                n |= -1i64 << shift;
            }
            return Some((n, at));
        }
        if shift > 70 {
            return None;
        }
    }
}

fn put_uleb(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        if n == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_sleb(out: &mut Vec<u8>, mut n: i64) {
    loop {
        let b = (n & 0x7f) as u8;
        n >>= 7;
        let done = (n == 0 && b & 0x40 == 0) || (n == -1 && b & 0x40 != 0);
        if done {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// A module's sections: (id, where the body starts, where it ends).
fn sections(module: &[u8]) -> Option<Vec<(u8, usize, usize)>> {
    if module.get(..4) != Some(b"\0asm".as_slice()) || module.len() < 8 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = 8;
    while at < module.len() {
        let id = module[at];
        let (size, body) = uleb(module, at + 1)?;
        let end = body.checked_add(usize::try_from(size).ok()?)?;
        if end > module.len() {
            return None;
        }
        out.push((id, body, end));
        at = end;
    }
    Some(out)
}

fn body<'a>(module: &'a [u8], secs: &[(u8, usize, usize)], id: u8) -> Option<&'a [u8]> {
    secs.iter().find(|s| s.0 == id).map(|s| &module[s.1..s.2])
}

/// Past a constant expression ending in `end`: the forms a module of ours
/// has in a global or a data offset.
fn skip_const_expr(b: &[u8], mut at: usize) -> Option<usize> {
    loop {
        let op = *b.get(at)?;
        at += 1;
        at = match op {
            0x0b => return Some(at),
            0x41 | 0x42 => sleb(b, at)?.1,
            0x43 => at + 4,
            0x44 => at + 8,
            0x23 | 0xd2 => uleb(b, at)?.1,
            0xd0 => at + 1,
            // extended constants: i32/i64 add, sub, mul
            0x6a | 0x6b | 0x6c | 0x7c | 0x7d | 0x7e => at,
            _ => return None,
        };
    }
}

/// The value of an `i32.const N end` expression at `at`, and where it ends.
fn i32_const_expr(b: &[u8], at: usize) -> Option<(i64, usize)> {
    if *b.get(at)? != 0x41 {
        return None;
    }
    let (n, after) = sleb(b, at + 1)?;
    (*b.get(after)? == 0x0b).then_some((n, after + 1))
}

fn limits_skip(b: &[u8], at: usize) -> Option<usize> {
    let flags = *b.get(at)?;
    let mut at = uleb(b, at + 1)?.1;
    if flags & 1 != 0 {
        at = uleb(b, at)?.1;
    }
    Some(at)
}

/// How many functions a module imports: they come first in its index space.
fn imported_functions(imports: Option<&[u8]>) -> Option<u64> {
    let Some(b) = imports else { return Some(0) };
    let (count, mut at) = uleb(b, 0)?;
    let mut funcs = 0;
    for _ in 0..count {
        for _ in 0..2 {
            let (len, after) = uleb(b, at)?;
            at = after.checked_add(usize::try_from(len).ok()?)?;
        }
        let kind = *b.get(at)?;
        at += 1;
        at = match kind {
            0 => {
                funcs += 1;
                uleb(b, at)?.1
            }
            1 => limits_skip(b, at + 1)?,
            2 => limits_skip(b, at)?,
            3 => at + 2,
            4 => uleb(b, at + 1)?.1,
            _ => return None,
        };
    }
    Some(funcs)
}

/// An export's index, by name and kind (0 a function, 3 a global).
fn exported(exports: Option<&[u8]>, name: &str, kind: u8) -> Option<u64> {
    let b = exports?;
    let (count, mut at) = uleb(b, 0)?;
    for _ in 0..count {
        let (len, after) = uleb(b, at)?;
        let end = after.checked_add(usize::try_from(len).ok()?)?;
        let this = b.get(after..end)?;
        let k = *b.get(end)?;
        let (index, next) = uleb(b, end + 1)?;
        if this == name.as_bytes() && k == kind {
            return Some(index);
        }
        at = next;
    }
    None
}

/// The address the `wasmplc_py_heap` function returns: its body is
/// `i32.const ADDRESS end`, with no locals.
fn heap_words_at(module: &[u8], secs: &[(u8, usize, usize)]) -> Option<u32> {
    let func = exported(body(module, secs, 7), HEAP_EXPORT, 0)?;
    let defined = func.checked_sub(imported_functions(body(module, secs, 2))?)?;
    let code = body(module, secs, 10)?;
    let (count, mut at) = uleb(code, 0)?;
    if defined >= count {
        return None;
    }
    for _ in 0..defined {
        let (size, after) = uleb(code, at)?;
        at = after.checked_add(usize::try_from(size).ok()?)?;
    }
    let (_size, fn_at) = uleb(code, at)?;
    let (locals, expr) = uleb(code, fn_at)?;
    if locals != 0 {
        return None;
    }
    let (addr, _) = i32_const_expr(code, expr)?;
    u32::try_from(addr).ok()
}

/// Every active data segment of memory 0: (its address, where its bytes
/// are in the data section's body, how many).
fn data_segments(data: &[u8]) -> Option<Vec<(u64, usize, usize)>> {
    let (count, mut at) = uleb(data, 0)?;
    let mut out = Vec::new();
    for _ in 0..count {
        let (flags, after) = uleb(data, at)?;
        at = after;
        let offset = match flags {
            0 => {
                let (n, after) = i32_const_expr(data, at)?;
                at = after;
                Some(n)
            }
            1 => None,
            2 => {
                let (mem, after) = uleb(data, at)?;
                let (n, after) = i32_const_expr(data, after)?;
                at = after;
                (mem == 0).then_some(n)
            }
            _ => return None,
        };
        let (len, bytes_at) = uleb(data, at)?;
        let len = usize::try_from(len).ok()?;
        at = bytes_at.checked_add(len)?;
        if at > data.len() {
            return None;
        }
        if let Some(n) = offset {
            out.push((u64::try_from(n).ok()?, bytes_at, len));
        }
    }
    Some(out)
}

/// Where in the data section's body the 12 bytes at `addr` are.
fn words_in_data(data: &[u8], addr: u32) -> Option<usize> {
    let addr = u64::from(addr);
    data_segments(data)?
        .into_iter()
        .find(|&(at, _, len)| at <= addr && addr + 12 <= at + len as u64)
        .map(|(at, bytes_at, _)| bytes_at + (addr - at) as usize)
}

fn word(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// A module's Python heap, or None for one without (no Python tasks, or
/// a module built before 2026-12-21, whose heap is a fixed array).
pub fn py_heap(module: &[u8]) -> Option<PyHeap> {
    let secs = sections(module)?;
    let addr = heap_words_at(module, &secs)?;
    let data = body(module, &secs, 11)?;
    let at = words_in_data(data, addr)?;
    Some(PyHeap {
        start: word(data, at),
        bytes: word(data, at + 4),
        stack_limit: word(data, at + 8),
    })
}

/// The module with MicroPython's recursion limit set to `bytes`: one word
/// in place, every other byte as it was.
pub fn set_stack_limit(module: &[u8], bytes: u32) -> Result<Vec<u8>, String> {
    let secs = sections(module).ok_or("not a module this can read")?;
    let addr = heap_words_at(module, &secs).ok_or("the module has no Python heap")?;
    let data_sec = secs
        .iter()
        .find(|s| s.0 == 11)
        .ok_or("the module has no data")?;
    let at = words_in_data(&module[data_sec.1..data_sec.2], addr)
        .ok_or("the heap's words are in no data segment")?;
    let mut out = module.to_vec();
    let word_at = data_sec.1 + at + 8;
    out[word_at..word_at + 4].copy_from_slice(&bytes.to_le_bytes());
    Ok(out)
}

/// The value the module's exported `__heap_base` starts as, if it exports
/// one: where WAMR ends its memory (see the module doc).
pub fn exported_heap_base(module: &[u8]) -> Option<u64> {
    let secs = sections(module)?;
    let index = exported(body(module, &secs, 7), "__heap_base", 3)?;
    let globals = body(module, &secs, 6)?;
    let (count, mut at) = uleb(globals, 0)?;
    // Imported globals come first in the index space; ours import none.
    for i in 0..count {
        at += 2; // value type, mutability (a numeric type is one byte)
        if i == index {
            let (n, _) = i32_const_expr(globals, at)?;
            return u64::try_from(n).ok();
        }
        at = skip_const_expr(globals, at)?;
    }
    None
}

/// The module with its Python heap set to `bytes` (see the module doc):
/// an error for a module without one, or one this cannot read.
pub fn set_py_heap(module: &[u8], bytes: u32) -> Result<Vec<u8>, String> {
    let secs = sections(module).ok_or("not a module this can read")?;
    let addr = heap_words_at(module, &secs).ok_or("the module has no Python heap")?;
    let data_sec = secs
        .iter()
        .find(|s| s.0 == 11)
        .ok_or("the module has no data")?;
    let data = &module[data_sec.1..data_sec.2];
    let at = words_in_data(data, addr).ok_or("the heap's words are in no data segment")?;
    let start = word(data, at);
    let end = u64::from(start) + u64::from(bytes);
    if end > u64::from(u32::MAX) {
        return Err("the heap would end past 4 GB".into());
    }
    let heap_global = exported(body(module, &secs, 7), "__heap_base", 3);

    let mut out = module[..8].to_vec();
    for &(id, from, to) in &secs {
        let old = &module[from..to];
        let new: Vec<u8> = match id {
            11 => {
                let mut d = old.to_vec();
                d[at + 4..at + 8].copy_from_slice(&bytes.to_le_bytes());
                d
            }
            6 if heap_global.is_some() => {
                let index = heap_global.unwrap_or_default();
                let (count, mut p) = uleb(old, 0).ok_or("an unreadable global section")?;
                let mut g = old[..p].to_vec();
                for i in 0..count {
                    let head = old.get(p..p + 2).ok_or("an unreadable global")?;
                    let expr = p + 2;
                    let after = skip_const_expr(old, expr).ok_or("an unreadable global")?;
                    g.extend_from_slice(head);
                    if i == index {
                        i32_const_expr(old, expr).ok_or("__heap_base is not a constant")?;
                        g.push(0x41);
                        put_sleb(&mut g, end as i64);
                        g.push(0x0b);
                    } else {
                        g.extend_from_slice(&old[expr..after]);
                    }
                    p = after;
                }
                g.extend_from_slice(&old[p..]);
                g
            }
            5 => {
                let (count, p) = uleb(old, 0).ok_or("an unreadable memory section")?;
                if count == 0 {
                    old.to_vec()
                } else {
                    let flags = *old.get(p).ok_or("an unreadable memory")?;
                    if flags & 0x04 != 0 {
                        return Err("a 64-bit memory".into());
                    }
                    let (_min, q) = uleb(old, p + 1).ok_or("an unreadable memory")?;
                    let pages = end.div_ceil(PAGE).max(1);
                    let mut m = old[..p].to_vec();
                    m.push(flags);
                    put_uleb(&mut m, pages);
                    let mut rest = q;
                    if flags & 1 != 0 {
                        let (max, r) = uleb(old, q).ok_or("an unreadable memory")?;
                        put_uleb(&mut m, max.max(pages));
                        rest = r;
                    }
                    m.extend_from_slice(&old[rest..]);
                    m
                }
            }
            _ => old.to_vec(),
        };
        out.push(id);
        put_uleb(&mut out, new.len() as u64);
        out.extend_from_slice(&new);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module as the toolchain builds one, by hand: memory 1 page,
    /// `__heap_base` exported (global 1), the heap's words at 1024 in one
    /// data segment, and `wasmplc_py_heap` (function 1, after an imported
    /// one) returning their address.
    fn module(heap_base_export: bool) -> Vec<u8> {
        let mut m = b"\0asm\x01\0\0\0".to_vec();
        let mut sec = |id: u8, body: Vec<u8>| {
            m.push(id);
            put_uleb(&mut m, body.len() as u64);
            m.extend_from_slice(&body);
        };
        sec(1, vec![1, 0x60, 0, 1, 0x7f]); // type 0: () -> i32
        sec(2, [vec![1, 1, b'e', 1, b'f', 0, 0]].concat()); // import e.f, func
        sec(3, vec![1, 0]); // one function, type 0
        sec(5, vec![1, 0, 1]); // memory min 1
        let mut g = vec![2, 0x7f, 1, 0x41];
        put_sleb(&mut g, 4096);
        g.push(0x0b);
        g.extend_from_slice(&[0x7f, 0, 0x41]);
        put_sleb(&mut g, 2048);
        g.push(0x0b);
        sec(6, g);
        let mut e = vec![if heap_base_export { 2 } else { 1 }];
        e.push(HEAP_EXPORT.len() as u8);
        e.extend_from_slice(HEAP_EXPORT.as_bytes());
        e.extend_from_slice(&[0, 1]);
        if heap_base_export {
            e.push(11);
            e.extend_from_slice(b"__heap_base");
            e.extend_from_slice(&[3, 1]);
        }
        sec(7, e);
        let mut f = vec![0, 0x41];
        put_sleb(&mut f, 1024);
        f.push(0x0b);
        let mut c = vec![1];
        put_uleb(&mut c, f.len() as u64);
        c.extend_from_slice(&f);
        sec(10, c);
        let mut d = vec![1, 0, 0x41];
        put_sleb(&mut d, 1016);
        d.push(0x0b);
        d.push(20);
        d.extend_from_slice(&[0xaa; 8]);
        d.extend_from_slice(&2048u32.to_le_bytes());
        d.extend_from_slice(&(48u32 * 1024).to_le_bytes());
        d.extend_from_slice(&(24u32 * 1024).to_le_bytes());
        sec(11, d);
        sec(0, [vec![4], b"keep".to_vec(), vec![9, 9]].concat());
        m
    }

    #[test]
    fn the_heap_is_read_through_its_export() {
        assert_eq!(
            py_heap(&module(true)),
            Some(PyHeap {
                start: 2048,
                bytes: 48 * 1024,
                stack_limit: 24 * 1024
            })
        );
        assert_eq!(exported_heap_base(&module(true)), Some(2048));
        assert_eq!(exported_heap_base(&module(false)), None);
    }

    #[test]
    fn setting_it_moves_the_three_together() {
        let set = set_py_heap(&module(true), 100_000).unwrap();
        assert_eq!(
            py_heap(&set),
            Some(PyHeap {
                start: 2048,
                bytes: 100_000,
                stack_limit: 24 * 1024
            })
        );
        assert_eq!(exported_heap_base(&set), Some(102_048));
        // two pages cover 102,048 bytes
        let secs = sections(&set).unwrap();
        assert_eq!(body(&set, &secs, 5), Some(&[1u8, 0, 2][..]));
        // the 0xaa before the words, and the custom section, untouched
        assert!(set.windows(8).any(|w| w == [0xaa; 8]));
        assert!(set.ends_with(&[b'k', b'e', b'e', b'p', 9, 9]));
        // and back again, byte for byte
        assert_eq!(set_py_heap(&set, 48 * 1024).unwrap(), {
            // the build's memory was 1 page: the set says what covers it
            set_py_heap(&module(true), 48 * 1024).unwrap()
        });
    }

    #[test]
    fn without_a_heap_base_export_only_the_word_and_the_pages_move() {
        let set = set_py_heap(&module(false), 10_000).unwrap();
        assert_eq!(py_heap(&set).unwrap().bytes, 10_000);
        assert_eq!(exported_heap_base(&set), None);
    }

    #[test]
    fn the_recursion_limit_is_one_word() {
        let m = module(true);
        let set = set_stack_limit(&m, 3000).unwrap();
        assert_eq!(set.len(), m.len());
        assert_eq!(py_heap(&set).unwrap().stack_limit, 3000);
        assert_eq!(set.iter().zip(&m).filter(|(a, b)| a != b).count(), 2);
    }

    #[test]
    fn a_module_without_a_heap_is_said_so() {
        let plain = b"\0asm\x01\0\0\0".to_vec();
        assert_eq!(py_heap(&plain), None);
        assert!(set_py_heap(&plain, 1).is_err());
    }
}
