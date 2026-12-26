//! Hot-code placement for Python programs: which functions wamrc should
//! place together (`wamrc --hot-funcs`, a WasmPLC fork option).
//!
//! WHY. An AOT program runs from flash through the controller's
//! instruction cache, 16 or 32 KB on an ESP32-S3, and a Python program's
//! hot code is the MicroPython VM: its bytecode loop and a handful of
//! helpers, about 19 KB on the S3. Where those functions land in the
//! program is chance, and with a small cache the chance decides the
//! speed: on the bench S3 N16R8 the same loop program scanned in 1.72 to
//! 2.59 ms depending on the build, and in 1.74 - 1.76 ms with the ten
//! below placed together (2026-12-19). wamrc puts the listed functions in `.text.hot.`, which
//! WAMR's AOT format already lays out as one block, so any runtime loads
//! the result.
//!
//! HOW. The functions are named here, and found by name in the module's
//! name section right after wasm-opt (run with `-g` to keep it). The
//! name section then goes, as wasm-opt's `-Os` dropped it before, and
//! their indices stay in a custom section, `wasmplc.hot`: `425,149,...`,
//! the form `--hot-funcs` takes. [`super::aot::aot_compile`] passes it on
//! to a wamrc that has the option, and to no other.

use wasmplc_modkit::wasm_sections::{custom_section, leb128_u_read, read_custom_section};

/// The custom section with the hot functions' indices.
pub const HOT_SECTION: &str = "wasmplc.hot";

/// The MicroPython VM's hottest functions, hottest first: the ten that
/// took 92% of a loop program's time in a V8 profile (the same ten in an
/// exception-heavy one). Names the module does not have are skipped:
/// `mp_execute_bytecode_body` is the bytecode loop split from its setjmp
/// (wasm_eh.rs), in case it survives wasm-opt as a function of its own; today
/// wasm-opt inlines it into its one caller, `mp_execute_bytecode`.
pub const PY_HOT_FUNCTIONS: &[&str] = &[
    "mp_execute_bytecode",
    "mp_execute_bytecode_body",
    "mp_obj_subscr",
    "mp_map_lookup",
    "mp_binary_op",
    "list_subscr",
    "mp_get_index",
    "mp_load_global",
    "mp_obj_is_true",
    "gc_alloc",
    "fun_bc_call",
];

const MODULE_HEADER: &[u8; 8] = b"\0asm\x01\0\0\0";

/// One section: its id, and where it starts, where its body starts and
/// where it ends.
struct Section {
    id: u8,
    start: usize,
    body: usize,
    end: usize,
}

/// The module's sections in order, or None when it is not a module or is
/// cut short.
fn sections(module: &[u8]) -> Option<Vec<Section>> {
    if module.get(..MODULE_HEADER.len()) != Some(MODULE_HEADER.as_slice()) {
        return None;
    }
    let mut out = Vec::new();
    let mut at = MODULE_HEADER.len();
    while let Some(&id) = module.get(at) {
        let (size, body) = leb128_u_read(module, at + 1)?;
        let end = body.checked_add(usize::try_from(size).ok()?)?;
        if end > module.len() {
            return None;
        }
        out.push(Section {
            id,
            start: at,
            body,
            end,
        });
        at = end;
    }
    Some(out)
}

/// A custom section's name and where its payload starts.
fn custom_name<'a>(module: &'a [u8], s: &Section) -> Option<(&'a str, usize)> {
    let (length, at) = leb128_u_read(module, s.body)?;
    let end = at.checked_add(usize::try_from(length).ok()?)?;
    let name = std::str::from_utf8(module.get(at..end.min(s.end))?).ok()?;
    Some((name, end))
}

/// How many functions the module imports: the function index space
/// starts with them, and `--hot-funcs` counts defined functions only.
fn imported_functions(module: &[u8], s: &Section) -> Option<u32> {
    let leb = |at: usize| leb128_u_read(module, at).filter(|(_, next)| *next <= s.end);
    let skip_name = |at: usize| {
        let (length, at) = leb(at)?;
        at.checked_add(usize::try_from(length).ok()?)
    };
    let skip_limits = |at: usize| {
        let flags = *module.get(at)?;
        let (_, at) = leb(at + 1)?;
        if flags & 1 != 0 {
            leb(at).map(|(_, at)| at)
        } else {
            Some(at)
        }
    };
    let (count, mut at) = leb(s.body)?;
    let mut functions = 0u32;
    for _ in 0..count {
        at = skip_name(skip_name(at)?)?;
        let kind = *module.get(at)?;
        at += 1;
        at = match kind {
            0 => {
                functions += 1;
                leb(at)?.1
            }
            1 => skip_limits(at + 1)?, // table: reftype, limits
            2 => skip_limits(at)?,     // memory: limits
            3 => at + 2,               // global: valtype, mutability
            4 => leb(at + 1)?.1,       // tag: attribute, type index
            _ => return None,
        };
    }
    Some(functions)
}

/// The function names subsection of a name section's payload:
/// (function index, name) pairs.
fn function_names(payload: &[u8]) -> Option<Vec<(u64, String)>> {
    let mut at = 0;
    while let Some(&id) = payload.get(at) {
        let (size, body) = leb128_u_read(payload, at + 1)?;
        let end = body.checked_add(usize::try_from(size).ok()?)?;
        if id == 1 {
            let (count, mut p) = leb128_u_read(payload, body)?;
            let mut names = Vec::new();
            for _ in 0..count {
                let (index, q) = leb128_u_read(payload, p)?;
                let (length, q) = leb128_u_read(payload, q)?;
                let name_end = q.checked_add(usize::try_from(length).ok()?)?;
                let name = String::from_utf8_lossy(payload.get(q..name_end)?).into_owned();
                names.push((index, name));
                p = name_end;
            }
            return Some(names);
        }
        at = end;
    }
    None
}

/// The module without its name section, and with a [`HOT_SECTION`] listing
/// the defined-function indices of `hot` that its names give, in `hot`'s
/// order. A module with no name section, or none of the names, gets no
/// [`HOT_SECTION`]; something that is not a module comes back unchanged.
pub fn mark_hot_and_strip_names(module: &[u8], hot: &[&str]) -> Vec<u8> {
    let Some(sections) = sections(module) else {
        return module.to_vec();
    };
    let mut names = None;
    let mut imports = Some(0);
    let mut out = MODULE_HEADER.to_vec();
    for s in &sections {
        if s.id == 2 {
            imports = imported_functions(module, s);
        }
        if s.id == 0 {
            if let Some(("name", payload)) = custom_name(module, s) {
                names = function_names(&module[payload..s.end]);
                continue;
            }
        }
        out.extend_from_slice(&module[s.start..s.end]);
    }
    if let (Some(names), Some(imports)) = (names, imports) {
        let mut indices: Vec<u64> = Vec::new();
        for wanted in hot {
            let found = names
                .iter()
                .find(|(index, name)| name == wanted && *index >= u64::from(imports));
            if let Some((index, _)) = found {
                let defined = index - u64::from(imports);
                if !indices.contains(&defined) {
                    indices.push(defined);
                }
            }
        }
        if !indices.is_empty() {
            let text: Vec<String> = indices.iter().map(u64::to_string).collect();
            out.extend(custom_section(HOT_SECTION, text.join(",").as_bytes()));
        }
    }
    out
}

/// The `--hot-funcs` list a module carries, if it carries one that is
/// just indices and commas.
pub fn hot_funcs_of(module: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(read_custom_section(module, HOT_SECTION)?).ok()?;
    let well_formed = !text.is_empty()
        && text
            .split(',')
            .all(|n| !n.is_empty() && n.len() <= 10 && n.bytes().all(|b| b.is_ascii_digit()));
    well_formed.then(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasmplc_modkit::wasm_sections::leb128_u;

    fn section(id: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![id];
        out.extend(leb128_u(body.len() as u64));
        out.extend_from_slice(body);
        out
    }

    fn name_section(names: &[(u64, &str)]) -> Vec<u8> {
        let mut functions = leb128_u(names.len() as u64);
        for (index, name) in names {
            functions.extend(leb128_u(*index));
            functions.extend(leb128_u(name.len() as u64));
            functions.extend_from_slice(name.as_bytes());
        }
        let mut payload = section(0, b"\x06module"); // module name subsection
        payload.extend(section(1, &functions));
        custom_section("name", &payload)
    }

    /// A module with one imported function, one imported memory, a type
    /// section and a name section.
    fn module() -> Vec<u8> {
        let mut m = MODULE_HEADER.to_vec();
        m.extend(section(1, b"\x01\x60\x00\x00")); // one type: () -> ()
        let mut imports = vec![2u8];
        imports.extend(b"\x03env\x01f\x00\x00"); // env.f: function, type 0
        imports.extend(b"\x03env\x03mem\x02\x01\x01\x02"); // env.mem: memory 1..2
        m.extend(section(2, &imports));
        m.extend(name_section(&[
            (0, "f"),
            (1, "gc_alloc"),
            (2, "mp_execute_bytecode"),
            (3, "other"),
        ]));
        m
    }

    #[test]
    fn hot_names_become_defined_indices_in_list_order() {
        let out = mark_hot_and_strip_names(&module(), PY_HOT_FUNCTIONS);
        // mp_execute_bytecode is function 2, the second defined one (1);
        // gc_alloc function 1, defined 0. The list's order is kept.
        assert_eq!(hot_funcs_of(&out).as_deref(), Some("1,0"));
        assert!(read_custom_section(&out, "name").is_none());
    }

    #[test]
    fn an_imported_function_is_never_hot() {
        let out = mark_hot_and_strip_names(&module(), &["f"]);
        assert_eq!(hot_funcs_of(&out), None);
    }

    #[test]
    fn no_names_no_hot_section_and_the_rest_unchanged() {
        let m = module();
        let mut without = MODULE_HEADER.to_vec();
        let s = sections(&m).unwrap();
        for sec in &s[..2] {
            without.extend_from_slice(&m[sec.start..sec.end]);
        }
        assert_eq!(mark_hot_and_strip_names(&without, PY_HOT_FUNCTIONS), without);
        assert_eq!(mark_hot_and_strip_names(b"not wasm", PY_HOT_FUNCTIONS), b"not wasm");
    }

    #[test]
    fn only_digits_and_commas_are_passed_on() {
        let mut m = MODULE_HEADER.to_vec();
        m.extend(custom_section(HOT_SECTION, b"1,2;rm"));
        assert_eq!(hot_funcs_of(&m), None);
        let mut m = MODULE_HEADER.to_vec();
        m.extend(custom_section(HOT_SECTION, b"12,3"));
        assert_eq!(hot_funcs_of(&m).as_deref(), Some("12,3"));
    }
}
