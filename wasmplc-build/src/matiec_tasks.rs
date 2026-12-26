//! matiec_tasks - real per-task metadata + an opt-in per-task profiling
//! entry point, bridging matiec's internal task dispatch to WasmPLC's ABI.
//! Ported from ../matiec_tasks.py.
//!
//! matiec bundles every configured TASK into one RES0_run__(tick) function
//! (wasmplc-core/spec/abi.md §3), gating each PROGRAM instance's body call
//! by a tick-modulo divisor internal to that function - invisible to
//! WasmPLC's own glue, which only ever sees one opaque scan() call. Real
//! per-task *timing* needs the host to call into wasm once per task
//! (wasmplc-core/spec/abi.md's zero-imports rule means wasm can't read a
//! clock itself) - this module makes that possible without touching
//! scan()'s hot path at all: it generates a small additional task_run(idx)
//! export the host can call on demand (profiling only, never during normal
//! RUN).
//!
//! Each POU's `_body__` function is `static` inside matiec's generated
//! POUS.c - private to whichever translation unit textually #includes it.
//! Res0.c and Config0.c already both do this (each gets its own private
//! copy; that's why the functions are static in the first place - matiec
//! expects multiple independent includers). task_bridge.c takes the same
//! approach as a *third* independent includer of POUS.c, gaining its own
//! private copy of every body function to call directly - no modification
//! to POUS.c itself, and no risk of the duplicate-symbol link error that a
//! naive "strip static and share one copy" approach hits (confirmed by
//! hitting exactly that error against real matiec output before landing
//! on this design). The one thing that must come from matiec's real,
//! shared, non-static globals is each PROGRAM instance's *data*, so those
//! are still `extern`-declared here, same pattern matiec_retain already
//! uses.
//!
//! v0 scope: single RESOURCE, INTERVAL-triggered tasks only - the same
//! boundary matiec_retain already draws (multiple PROGRAM instances at
//! different rates within that one RESOURCE are supported).
//!
//! Public API:
//! - `pub const PY_IDLE_POU: &str`, `pub const PY_IDLE_INSTANCE: &str`
//! - `pub struct MatiecTask { name, interval_us: u64, divisor: u64,
//!   pou_func, instance_global }` - parse_tasks' dicts.
//! - `pub fn gate_divisors(gen_dir: &Path) -> Result<IndexMap<String, u64>, GenerateError>`
//! - `pub fn common_ticktime_us(gen_dir: &Path) -> Result<u64, GenerateError>`
//! - `pub fn parse_tasks(gen_dir: &Path) -> Result<Vec<MatiecTask>, GenerateError>`
//! - `pub fn instrument_task_dispatch(gen_dir: &Path, tasks: &[MatiecTask]) -> Result<usize, GenerateError>`
//! - `pub fn generate_task_bridge(gen_dir: &Path) -> Result<Vec<Field>, GenerateError>`
//!   — the wasmplc.tasks entries, `{name, interval_us, divisor}` maps.
//!
//! Errors: the Python's SpecError is `GenerateError::Spec`, an unreadable
//! or unwritable file `GenerateError::Io`.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::{Captures, Regex};
use serde_json::Value;
use wasmplc_modkit::gen_layout::{Field, GenerateError, SpecError};
use wasmplc_modkit::python_text::{str_list_repr, str_repr};

use crate::matiec_symbols::sorted_c_files;
use crate::matiec_values::{python_int, python_regex, read_text};

/// RES0_run__'s body: matiec always emits exactly this shape (confirmed
/// against real compiled output for both single- and multi-task configs)
/// -- one gating assignment per task, `NAME = !(tick % DIVISOR);`, in the
/// same order the CONFIGURATION block declares its TASKs.
static TASK_GATE: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?m)^\s*(\w+)\s*=\s*!\(tick % (\d+)\);\s*$"));

/// The paired dispatch: `if (NAME) {\n    POUFUNC(&INSTANCE);\n  }`. The
/// `&INSTANCE` here is a macro alias (see INSTANCE_ALIAS below), not the
/// real linkable global -- resolved via that alias map before use.
static TASK_DISPATCH: LazyLock<Regex> = LazyLock::new(|| {
    python_regex(r"(?m)if\s*\(\s*(\w+)\s*\)\s*\{\s*\n\s*(\w+)\s*\(\s*&(\w+)\s*\)\s*;\s*\n\s*\}")
});

/// Each instance data global is declared under its real, mangled name
/// (`RES0__FAST_INST`) then aliased to the short name used elsewhere in the
/// file (`#define FAST_INST RES0__FAST_INST`) -- the alias is preprocessor-
/// local to Res0.c's own translation unit, so a separate TU like
/// task_bridge.c must `extern` the real mangled name, not the alias.
static INSTANCE_ALIAS: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?m)^#define (\w+) (\w+)\s*$"));

/// `void RES0_run__(unsigned long tick) {` - the resource's per-tick
/// entry, named after the RESOURCE, so matched rather than assumed.
static RESOURCE_RUN: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"(?m)^void\s+\w+_run__\s*\("));

/// Config0.c: `unsigned long long common_ticktime__ = 10000000ULL * 1ULL; /*ns*/`
/// -- a literal compile-time constant, not something to be independently
/// re-derived from T#... source literals.
static COMMON_TICKTIME: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"common_ticktime__\s*=\s*(\d+)ULL\s*\*\s*(\d+)ULL\s*;"));

/// A decimal number matiec wrote (`\d+`).
fn number(text: &str) -> u128 {
    python_int(text)
        .and_then(|n| u128::try_from(n).ok())
        .expect("matiec writes these as decimal numbers")
}

/// The divisor a gating assignment names, as the Python's `int()`.
fn divisor_of(gate: &Captures) -> u64 {
    u64::try_from(number(&gate[2])).expect("a task divisor that fits 64 bits")
}

/// Every matiec-generated .c file except POUS.c (the build excludes it
/// from compilation too -- see its own comment on why). matiec names
/// Config*.c/Res*.c after the source's own CONFIGURATION/RESOURCE
/// identifiers verbatim (lowercase source -> lowercase filenames), so this
/// module can't assume any particular casing -- it identifies the
/// resource/config files by *content*, not by name, same as the build's
/// own `*.c` glob already does.
fn generated_c_files(gen_dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    Ok(sorted_c_files(gen_dir)?
        .into_iter()
        .filter(|f| f.file_name().is_some_and(|n| n != "POUS.c"))
        .collect())
}

/// The CONFIGURATION's own header (e.g. Config0.h) -- identified by
/// content like everything else here (the .c defining config_init__),
/// since matiec names these files after the source's identifiers. It
/// carries the __DECLARE_GLOBAL_PROTOTYPE lines for CONFIGURATION-level
/// VAR_GLOBALs; any TU that #includes POUS.c must include it first,
/// exactly as matiec's own Res*.c does -- POUS.c's __INIT_EXTERNAL/
/// __SET_EXTERNAL expansions call __GET_GLOBAL_x(), and without the
/// prototypes those calls implicitly declare as `int` and fail the
/// pointer-return conversion (found for real: VAR_EXTERNAL projects
/// compiled everywhere except task_bridge.c's translation unit).
fn find_config_header(gen_dir: &Path) -> std::io::Result<Option<String>> {
    for f in generated_c_files(gen_dir)? {
        if read_text(&f)?.contains("void config_init__") {
            let header = f.with_extension("h");
            if header.exists() {
                return Ok(header.file_name().map(|n| n.to_string_lossy().into_owned()));
            }
        }
    }
    Ok(None)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn find_resource_file(gen_dir: &Path) -> Result<PathBuf, GenerateError> {
    let mut candidates = Vec::new();
    for f in generated_c_files(gen_dir)? {
        if TASK_GATE.is_match(&read_text(&f)?) {
            candidates.push(f);
        }
    }
    if candidates.is_empty() {
        return Err(SpecError::new(format!(
            "no RESOURCE file with task gating assignments found in {} - did iec2c run?",
            gen_dir.display()
        ))
        .into());
    }
    if candidates.len() > 1 {
        let names: Vec<String> = candidates.iter().map(|c| file_name(c)).collect();
        return Err(SpecError::new(format!(
            "found {} RESOURCE files ({}) \
             -- multiple RESOURCEs per CONFIGURATION aren't supported yet (v0 scope, \
             same boundary matiec_retain.py draws)",
            candidates.len(),
            str_list_repr(&names)
        ))
        .into());
    }
    Ok(candidates.remove(0))
}

fn common_ticktime_us_of(gen_dir: &Path) -> Result<u64, GenerateError> {
    for f in generated_c_files(gen_dir)? {
        if let Some(m) = COMMON_TICKTIME.captures(&read_text(&f)?) {
            let ticktime_ns = number(&m[1]) * number(&m[2]);
            if !ticktime_ns.is_multiple_of(1000) {
                return Err(SpecError::new(format!(
                    "common_ticktime__ ({ticktime_ns}ns) isn't a whole number of microseconds"
                ))
                .into());
            }
            return Ok(u64::try_from(ticktime_ns / 1000).expect("a tick that fits 64 bits"));
        }
    }
    Err(SpecError::new(format!(
        "couldn't find common_ticktime__ in any generated file under {}",
        gen_dir.display()
    ))
    .into())
}

/// The generated idle program a Python-only project carries (matiec's
/// grammar requires at least one PROGRAM per RESOURCE; the Python tasks
/// themselves are declared as programless TASKs for the time base). The
/// name is RESERVED: everything downstream filters on it, so the idle
/// never surfaces in wasmplc.tasks, task_run indices, symbols, or the
/// Workbench - it exists only to satisfy a grammar.
pub const PY_IDLE_POU: &str = "WASMPLC_PY_IDLE";
pub const PY_IDLE_INSTANCE: &str = "WASMPLC_PY_IDLE_INST";

/// Every gating assignment of `res_text`, as the Python's dict
/// comprehension built it: a name seen again keeps its first place and
/// takes the later divisor.
fn divisors_in(res_text: &str) -> IndexMap<String, u64> {
    TASK_GATE
        .captures_iter(res_text)
        .map(|m| (m[1].to_owned(), divisor_of(&m)))
        .collect()
}

/// Every TASK's tick-modulo divisor, from matiec's own gating assignments
/// -- INCLUDING programless tasks (the Python ones), which get a gate but
/// no dispatch. matiec computes common_ticktime as the GCD of all declared
/// intervals (verified: 20 ms + 30 ms tasks yield a 10 ms tick with
/// divisors 2 and 3), so these divisors are exact for any interval
/// combination. Keys are matiec's spelling (uppercased).
pub fn gate_divisors(gen_dir: &Path) -> Result<IndexMap<String, u64>, GenerateError> {
    let res_text = read_text(&find_resource_file(gen_dir)?)?;
    Ok(divisors_in(&res_text))
}

/// matiec's compile-time common tick, in microseconds - the one time base
/// every task (IEC and Python alike) is scheduled against.
pub fn common_ticktime_us(gen_dir: &Path) -> Result<u64, GenerateError> {
    common_ticktime_us_of(gen_dir)
}

/// A task of matiec's RES0_run__, in declaration order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MatiecTask {
    pub name: String,
    pub interval_us: u64,
    pub divisor: u64,
    pub pou_func: String,
    pub instance_global: String,
}

/// Returns task metadata in declaration order: {name, interval_us,
/// divisor, pou_func, instance_global}. The reserved Python idle
/// program's dispatch is filtered out - it is grammar scaffolding, not a
/// task the host should ever see.
pub fn parse_tasks(gen_dir: &Path) -> Result<Vec<MatiecTask>, GenerateError> {
    let res_file = find_resource_file(gen_dir)?;
    let res_text = read_text(&res_file)?;

    let divisor_by_name = divisors_in(&res_text);
    if divisor_by_name.is_empty() {
        return Err(SpecError::new(format!(
            "no task gating assignments found in {} - expected matiec's RES0_run__ shape",
            res_file.display()
        ))
        .into());
    }

    let alias_to_real: IndexMap<&str, &str> = INSTANCE_ALIAS
        .captures_iter(&res_text)
        .map(|m| {
            let (alias, real) = (m.get(1).expect("group 1"), m.get(2).expect("group 2"));
            (alias.as_str(), real.as_str())
        })
        .collect();

    let ticktime_us = common_ticktime_us_of(gen_dir)?;

    let idle_body = format!("{PY_IDLE_POU}_body__");
    let mut tasks = Vec::new();
    for m in TASK_DISPATCH.captures_iter(&res_text) {
        let (name, pou_func, instance_alias) = (&m[1], &m[2], &m[3]);
        if pou_func == idle_body {
            continue; // grammar scaffolding for Python-only projects
        }
        let Some(instance_global) = alias_to_real.get(instance_alias) else {
            return Err(SpecError::new(format!(
                "instance alias {} in {} has no matching \
                 '#define {instance_alias} <real name>' -- expected matiec's RES0_run__ shape",
                str_repr(instance_alias),
                res_file.display()
            ))
            .into());
        };
        let Some(&divisor) = divisor_by_name.get(name) else {
            return Err(SpecError::new(format!(
                "dispatch block for {} in {} has no matching gating assignment",
                str_repr(name),
                res_file.display()
            ))
            .into());
        };
        tasks.push(MatiecTask {
            name: name.to_owned(),
            interval_us: ticktime_us * divisor,
            divisor,
            pou_func: pou_func.to_owned(),
            instance_global: (*instance_global).to_owned(),
        });
    }

    // Zero remaining tasks is legal for exactly one shape: a Python-only
    // project, whose sole dispatch was the reserved idle. A CONFIGURATION
    // with no dispatches at ALL cannot come out of matiec (the grammar
    // requires a PROGRAM per RESOURCE), so nothing real is being hidden.
    Ok(tasks)
}

/// `1 << shift` in decimal, as a Python int writes it, at any size.
fn power_of_two_decimal(shift: usize) -> String {
    if shift < 128 {
        return (1u128 << shift).to_string();
    }
    // Little-endian decimal digits, doubled `shift` times.
    let mut digits = vec![1u8];
    for _ in 0..shift {
        let mut carry = 0;
        for digit in &mut digits {
            let doubled = *digit * 2 + carry;
            *digit = doubled % 10;
            carry = doubled / 10;
        }
        if carry > 0 {
            digits.push(carry);
        }
    }
    digits.iter().rev().map(|d| char::from(b'0' + d)).collect()
}

/// Records the running task around each dispatch in matiec's Res*.c.
/// Returns how many dispatch sites were instrumented.
///
/// The scan watchdog has to answer "which task was running" for a scan
/// that never returned, and it can only do that by reading linear memory
/// from outside - the module is stuck, so no export can be called
/// (wasmplc-core/spec/abi.md §3b). Something therefore has to record the
/// current task as it runs.
///
/// Linker `--wrap` is the obvious mechanism and does NOT work here: Res0.c
/// `#include`s POUS.c, so each body is *defined* in the same translation
/// unit as the call, the reference never reaches the linker, and the
/// wrapper is silently never called. (Confirmed on real matiec output -
/// the module built, exported its marker, and reported task null.)
///
/// So the dispatch site itself is edited, in the temporary directory iec2c
/// just wrote, adding two stores around a call matiec generated:
///
/// ```text
///     if (FAST) { FAST_P_body__(&INST0); }
///  -> if (FAST) { wasmplc_current_task = 1; FAST_P_body__(&INST0);
///                 wasmplc_current_task = 0; }
/// ```
///
/// matiec's dispatch, order and gating are untouched - this adds nothing
/// but the two stores. It is a text edit on generated code, which is only
/// acceptable because it anchors on the exact regex parse_tasks() already
/// depends on: if matiec's shape ever changes, that parse fails loudly
/// first, rather than this silently patching nothing.
///
/// Returns 0 (instrumenting nothing) when two tasks share one POU body:
/// the marker could not tell them apart, and naming the wrong task is
/// worse than naming none. IEC gives each PROGRAM instance exactly one
/// TASK, so that needs two tasks driving instances of the same PROGRAM
/// *type*.
pub fn instrument_task_dispatch(
    gen_dir: &Path,
    tasks: &[MatiecTask],
) -> Result<usize, GenerateError> {
    let mut by_func: IndexMap<&str, usize> = IndexMap::new();
    for t in tasks {
        *by_func.entry(t.pou_func.as_str()).or_default() += 1;
    }
    if by_func.values().any(|&n| n > 1) {
        return Ok(0);
    }

    let res_file = find_resource_file(gen_dir)?;
    let text = read_text(&res_file)?;
    let index_by_func: IndexMap<&str, usize> = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| (t.pou_func.as_str(), i + 1))
        .collect();
    let mut count = 0;

    let patched = TASK_DISPATCH.replace_all(&text, |m: &Captures| {
        let (gate, func, instance) = (&m[1], &m[2], &m[3]);
        let Some(&index) = index_by_func.get(func) else {
            return m[0].to_owned();
        };
        count += 1;
        format!(
            "if ({gate}) {{\n    \
             wasmplc_current_task = {index}; /* scan watchdog, wasmplc-core/spec/abi.md §3b */\n    \
             wasmplc_task_ran_mask |= {}u; /* per-task overrun attribution */\n    \
             wasmplc_task_runs++;\n    \
             {func}(&{instance});\n    \
             wasmplc_current_task = 0;\n  \
             }}",
            power_of_two_decimal(index - 1)
        )
    });
    if count == 0 {
        return Ok(0);
    }

    // Declare the marker immediately before the resource's run function
    // (named after the RESOURCE, so matched rather than hardcoded). It
    // cannot go at the top of the file: matiec's own includes have to come
    // first, and POUS.c is one of them.
    let Some(run_fn) = RESOURCE_RUN.find(&patched) else {
        return Err(SpecError::new(format!(
            "no resource run function found in {} - expected \
             matiec's 'void RES0_run__(unsigned long tick)' shape",
            file_name(&res_file)
        ))
        .into());
    };
    let declared = format!(
        "{}{}{}",
        &patched[..run_fn.start()],
        "extern unsigned int wasmplc_current_task;   /* wasmplc-toolchain/wasmplc-build/matiec_glue.c */\n\
         extern unsigned int wasmplc_task_ran_mask;  /* wasmplc-toolchain/wasmplc-build/matiec_glue.c */\n\
         extern unsigned int wasmplc_task_runs;      /* wasmplc-toolchain/wasmplc-build/matiec_glue.c */\n\n",
        &patched[run_fn.start()..]
    );
    std::fs::write(&res_file, declared)?;
    Ok(count)
}

/// Reads gen_dir/Res*.c + Config0.c, writes gen_dir/{task_layout.h,
/// task_bridge.c}. Returns task metadata shaped for the wasmplc.tasks
/// custom section (name/interval_us/divisor only -- pou_func/
/// instance_global are codegen-internal).
pub fn generate_task_bridge(gen_dir: &Path) -> Result<Vec<Field>, GenerateError> {
    let tasks = parse_tasks(gen_dir)?;
    let config_header = find_config_header(gen_dir)?;

    if tasks.is_empty() {
        // Python-only: the sole dispatch was the reserved idle. The bridge
        // still exists (matiec_glue.c links wasmplc_task_run
        // unconditionally) but dispatches nothing - Python indices are
        // routed by the glue before this is ever reached.
        std::fs::write(
            gen_dir.join("task_layout.h"),
            "/* task_layout.h - GENERATED by toolchain/matiec_tasks.py. Do not edit by hand. */\n\
             #ifndef WASMPLC_TASK_LAYOUT_H\n\
             #define WASMPLC_TASK_LAYOUT_H\n\
             #define WASMPLC_TASK_COUNT 0\n\
             #endif\n",
        )?;
        std::fs::write(
            gen_dir.join("task_bridge.c"),
            "/* task_bridge.c - GENERATED by toolchain/matiec_tasks.py. Do not edit by hand. */\n\
             #include \"task_layout.h\"\n\n\
             void wasmplc_task_run(unsigned int idx) {\n    \
             (void)idx; /* no IEC tasks - Python-only project */\n\
             }\n",
        )?;
        return Ok(Vec::new());
    }

    let header_lines = [
        "/* task_layout.h - GENERATED by toolchain/matiec_tasks.py. Do not edit by hand. */"
            .to_owned(),
        "#ifndef WASMPLC_TASK_LAYOUT_H".to_owned(),
        "#define WASMPLC_TASK_LAYOUT_H".to_owned(),
        String::new(),
        format!("#define WASMPLC_TASK_COUNT {}", tasks.len()),
        String::new(),
        "#endif".to_owned(),
    ];
    std::fs::write(
        gen_dir.join("task_layout.h"),
        header_lines.join("\n") + "\n",
    )?;

    // Instance globals can repeat across tasks only if two tasks drove the
    // same PROGRAM instance, which IEC 61131-3 configurations don't do --
    // each PROGRAM instance is WITH exactly one TASK -- so a plain extern
    // per task is always correct, no dedup needed.
    let mut bridge_lines: Vec<String> = vec![
        "/* task_bridge.c - GENERATED by toolchain/matiec_tasks.py. Do not edit by hand. */".into(),
        "#include \"task_layout.h\"".into(),
        String::new(),
        "#include \"iec_std_lib.h\"".into(),
        "#include \"accessor.h\"".into(),
        "#include \"POUS.h\"".into(),
    ];
    // CONFIGURATION-level VAR_GLOBAL prototypes -- must precede the POUS.c
    // include below, same order Res*.c itself uses (see
    // find_config_header's doc for the failure without it).
    if let Some(header) = &config_header {
        bridge_lines.push(format!("#include \"{header}\""));
    }
    bridge_lines.push(String::new());
    for t in &tasks {
        let pou = t.pou_func.strip_suffix("_body__").unwrap_or(&t.pou_func);
        bridge_lines.push(format!("extern {pou}_data__ {};", t.instance_global));
    }
    bridge_lines.extend([
        String::new(),
        // A private, static copy of every POU body function -- the same
        // role Res0.c/Config0.c already play as independent #includers of
        // POUS.c (see the module doc for why this, not `extern`, avoids a
        // duplicate-symbol link error).
        "#define GLOBAL_CAST static".into(),
        "#include \"POUS.c\"".into(),
        String::new(),
        "void wasmplc_task_run(unsigned int idx) {".into(),
        "    switch (idx) {".into(),
    ]);
    for (i, t) in tasks.iter().enumerate() {
        bridge_lines.push(format!(
            "        case {i}: {}(&{}); break;",
            t.pou_func, t.instance_global
        ));
    }
    bridge_lines.extend(["    }".into(), "}".into(), String::new()]);
    std::fs::write(gen_dir.join("task_bridge.c"), bridge_lines.join("\n"))?;

    Ok(tasks
        .into_iter()
        .map(|t| {
            let mut entry = Field::new();
            entry.insert("name".into(), Value::from(t.name));
            entry.insert("interval_us".into(), Value::from(t.interval_us));
            entry.insert("divisor".into(), Value::from(t.divisor));
            entry
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::power_of_two_decimal;

    #[test]
    fn powers_of_two_at_any_size() {
        assert_eq!(power_of_two_decimal(0), "1");
        assert_eq!(power_of_two_decimal(31), "2147483648");
        assert_eq!(
            power_of_two_decimal(130),
            "1361129467683753853853498429727072845824"
        );
    }
}
