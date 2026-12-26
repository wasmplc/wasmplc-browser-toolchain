//! matiec_aux - bridges non-located, non-retained variables (plain
//! PROGRAM-local VAR fields and FB member fields, e.g. a TON timer's `ET`)
//! into an "aux" region, so they can appear in wasmplc.symbols and be
//! watched - wasmplc-core/spec/abi.md's process image only ever covered
//! `AT`-located variables and matiec_retain's retain region only covers
//! `VAR RETAIN` fields; everything else (a plain top-level
//! `local_counter`, or `fill_tmr.ET`) had no exposure mechanism. Ported
//! from ../matiec_aux.py.
//!
//! The hard part isn't the region itself (same externs-to-real-globals
//! pattern matiec_retain already uses) -- it's telling a real public FB
//! member field (TON's `ET`/`Q`) apart from matiec's own private
//! implementation bookkeeping inside the same FB instance (TON's `STATE`/
//! `PREV_IN`/...), which VARIABLES.csv's flat `VAR` kind doesn't
//! distinguish at all. matiec_fb_interface answers that by parsing the
//! FB's own VAR_INPUT/VAR_OUTPUT declarations -- from the project's own
//! source for a user-defined FUNCTION_BLOCK, or from matiec's own lib/*.txt
//! for a standard one like TON (real source of truth, not a hardcoded
//! guess).
//!
//! v0 scope: FB instances declared directly inside a PROGRAM instance, not
//! nested inside another FB instance -- same single-level boundary
//! matiec_retain already draws for VAR RETAIN. Backup-only (no restore):
//! unlike retain, these aren't persisted state, they're recomputed live by
//! the program every scan, so there's nothing to restore on init.
//!
//! ARRAYS AND STRUCTURES are not in VARIABLES.csv at all; since 2026-10-23
//! they are read off the program text and expanded element by element
//! (`G[2,1]`, `P.INN.A`) by the same code that keeps RETAIN ones
//! (matiec_retain::aggregate_elements) - see `aggregate_groups`.
//!
//! Public API:
//! - `pub const MAX_AUX_BYTES: u64`
//! - `pub struct Unwatched { path, iec_type, why: Option<String> }` - the
//!   Python's `{path, type[, why]}` dicts.
//! - `pub fn generate_sfc_bridge(gen_dir: &Path) -> Result<usize, GenerateError>`
//! - `pub fn generate_aux_bridge(gen_dir: &Path, source_text: &str, matiec_lib: &Path)
//!   -> Result<(Vec<Field>, u64, Vec<Unwatched>), GenerateError>`
//!   — symbols are `{path, type, offset, size, flags[, of]}` maps.
//!
//! Errors: the Python's SpecError is `GenerateError::Spec`, an unreadable
//! or unwritable file `GenerateError::Io`.

use std::path::Path;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde_json::Value;
use wasmplc_modkit::gen_layout::{
    c_field, iec_type, layout_fields, offset_asserts, write_function, Field, GenerateError,
    SpecError,
};

use crate::matiec_fb_interface::parse_fb_interfaces;
use crate::matiec_retain::{
    aggregate_elements, declarations, extract_retain_fields, last_two_segments, owning_program,
    parse_programs_section, Declaration,
};
use crate::matiec_symbols::files_with_extension;
use crate::matiec_values::{
    copy_in, copy_out, python_regex, read_text, splitlines, strip, INCLUDE as VALUES_INCLUDE,
};

/// What the Linux runtime loads (wasmplc-runtime-linux/scan_engine.c
/// MAX_AUX_BYTES); a module whose aux region is larger is refused whole.
/// The controllers mirror a window of it, any size (wasmplc_amp.h).
pub const MAX_AUX_BYTES: u64 = 16384;

/// Where an array or structure that is not RETAIN is watched from - the
/// places an elementary one is (generate_aux_bridge): a program's own
/// variables, a function block's interface, and the CONFIGURATION's
/// globals. A function block's own VARs are its implementation, and stay
/// hidden; a CONSTANT is in the source already.
fn watched_blocks(pou_kind: &str) -> &'static [&'static str] {
    match pou_kind {
        "PROGRAM" => &["VAR", "VAR_INPUT", "VAR_OUTPUT"],
        "FUNCTION_BLOCK" => &["VAR_INPUT", "VAR_OUTPUT"],
        "CONFIGURATION" => &["VAR_GLOBAL"],
        _ => &[],
    }
}

/// A variable that would be a symbol but is not: a type with no slot in
/// the region, or an array or structure that says why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unwatched {
    pub path: String,
    pub iec_type: String,
    pub why: Option<String>,
}

/// (path, declaration, fields) per instance.
type AggregateGroup = (String, Declaration, Vec<Field>);

fn strings(items: &[&str]) -> Value {
    Value::from(items.iter().map(|s| Value::from(*s)).collect::<Vec<_>>())
}

fn text<'f>(f: &'f Field, key: &str) -> &'f str {
    f.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// `f.get(key)` where the Python tested it for truth: a non-empty string.
fn truthy_text<'f>(f: &'f Field, key: &str) -> Option<&'f str> {
    f.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

/// The arrays and structures that are not RETAIN, as (path, declaration,
/// fields) per instance, expanded into elements by the same code that
/// keeps RETAIN ones (matiec_retain::aggregate_elements) - matiec lists
/// neither - and those with no elements to give, as (declaration, why).
#[allow(clippy::type_complexity)]
fn aggregate_groups(
    source_text: &str,
    gen_dir: &Path,
    program_paths: &IndexMap<String, String>,
) -> Result<(Vec<AggregateGroup>, Vec<(Declaration, String)>), GenerateError> {
    let wanted: Vec<Declaration> = declarations(source_text)
        .into_iter()
        .filter(|d| {
            watched_blocks(&d.pou.0).contains(&d.block.as_str())
                && !d
                    .qualifiers
                    .iter()
                    .any(|q| q == "RETAIN" || q == "CONSTANT")
        })
        .collect();
    let program_list: Vec<&str> = program_paths.keys().map(String::as_str).collect();
    let mut groups = Vec::new();
    let mut refused = Vec::new();
    for (d, elements, why) in aggregate_elements(source_text, gen_dir, &wanted)? {
        if let Some(why) = why {
            refused.push((d, why));
            continue;
        }
        let in_fb = d.pou.0 == "FUNCTION_BLOCK";
        // A function block's interface is flagged as its elementary members
        // are; a program's own inputs and outputs, like theirs, are not.
        let flags: &[&str] = match (in_fb, d.block.as_str()) {
            (true, "VAR_INPUT") => &["input"],
            (true, "VAR_OUTPUT") => &["output"],
            _ => &[],
        };
        let mut by_owner: IndexMap<String, Vec<Field>> = IndexMap::new();
        for e in elements {
            // One level, as for an elementary member: a function block
            // inside a function block is not reached.
            if in_fb {
                let owner = e.owner.as_deref().unwrap_or_default();
                let parent = owner.rsplit_once('.').map_or(owner, |(parent, _)| parent);
                if !program_paths.contains_key(parent) {
                    continue;
                }
            }
            let program = match e.owner.as_deref().filter(|o| !o.is_empty()) {
                Some(_) => Value::from(owning_program(&e.path, &program_list)?),
                None => Value::Null,
            };
            let mut f = Field::new();
            f.insert("path".into(), Value::from(e.path.as_str()));
            f.insert("c_name".into(), Value::from(e.c_name.as_str()));
            f.insert("type".into(), Value::from(e.iec_type.as_str()));
            f.insert("flags".into(), strings(flags));
            f.insert("c_access".into(), Value::from(e.access.as_str()));
            f.insert(
                "extern".into(),
                e.extern_declaration
                    .as_deref()
                    .map_or(Value::Null, Value::from),
            );
            f.insert("of".into(), Value::Object(e.of.clone()));
            f.insert("program".into(), program);
            by_owner
                .entry(e.owner.clone().unwrap_or_default())
                .or_default()
                .push(f);
        }
        for (owner, group) in by_owner {
            let named = if owner.is_empty() {
                d.pou.1.clone()
            } else {
                owner
            };
            groups.push((format!("{named}.{}", d.name), d.clone(), group));
        }
    }
    Ok((groups, refused))
}

/// {fb_instance_path: fb_type} for every kind=FB row that ISN'T itself a
/// PROGRAM instance.
fn parse_fb_instance_rows(
    variables_text: &str,
    program_paths: &IndexMap<String, String>,
) -> IndexMap<String, String> {
    let mut instances = IndexMap::new();
    for line in splitlines(variables_text) {
        let parts: Vec<&str> = strip(line).split(';').collect();
        if parts.len() >= 5 && parts[1] == "FB" && !program_paths.contains_key(parts[2]) {
            instances.insert(parts[2].to_owned(), parts[4].to_owned());
        }
    }
    instances
}

/// matiec's own SFC machinery, as it appears in VARIABLES.csv's C-access
/// column for an SFC POU: step states (`PATH.IDLE.X` ->
/// `__step_list[0].X`), transition debug flags (`PATH.IDLE->ACTIVE` ->
/// `__debug_transition_list[0]`) and action states (`PATH.ACT.Q` ->
/// `__action_list[0].state`). None of these are user variables - and the
/// transition rows' field name (`A->B`) sits directly on the PROGRAM
/// instance, so without this skip they fall into the PROGRAM-local branch
/// and die in gen_layout's C-identifier check. Step/action rows only
/// survive the FB-lookup skip by accident; exclude all three from the
/// ORDINARY candidate path deliberately - step .X and action .Q re-enter
/// through sfc_state_fields below, with the SFC-aware access path they
/// actually need.
const SFC_INTERNAL_ACCESS: [&str; 3] =
    ["__step_list[", "__action_list[", "__debug_transition_list["];

/// The two SFC runtime states worth exposing: step activity
/// (`...INSTANCE.STEP.X` -> `__step_list[i].X`, the thing the SFC editor's
/// live step highlighting watches) and action activity (`...INSTANCE.ACT.Q`
/// -> `__action_list[i].state`). Both are flagged __IEC_BOOL_t in matiec's
/// STEP/ACTION structs (iec_types_all.h), so the C access ends `.value`
/// exactly like a plain program local. `.X`/`.T` and `.Q` are legal IEC
/// 61131-3 syntax (stepname.X, actionname.Q), so the CSV paths are real IEC
/// paths, not an invention. Transition debug flags stay unexposed (their
/// `A->B` names aren't identifiers anywhere).
static SFC_STATE: LazyLock<Regex> =
    LazyLock::new(|| python_regex(r"\.(__step_list\[\d+\]\.X|__action_list\[\d+\]\.state)$"));

fn sfc_state_fields(variables_text: &str, program_paths: &IndexMap<String, String>) -> Vec<Field> {
    let mut fields = Vec::new();
    for line in splitlines(variables_text) {
        let parts: Vec<&str> = strip(line).split(';').collect();
        if parts.len() < 6 || parts[1] != "VAR" {
            continue;
        }
        let (path, access) = (parts[2], parts[3]);
        let Some(m) = SFC_STATE.captures(access) else {
            continue;
        };
        let state = m.get(1).expect("group 1").as_str();
        let instance_path = &access[..m.get(0).expect("the match").start()];
        if !program_paths.contains_key(instance_path) {
            continue; // SFC inside a nested FB - same v0 boundary as the FB branch
        }
        let (resource, instance) = last_two_segments(instance_path);
        // Flag which SFC state this is: 'sfc-step' rows are ALSO the manual
        // -mode index space (spec/debugging.md §2.2, wasmplc-core/spec/abi.md) -
        // step k in wasmplc_sfc_set_step is the k-th 'sfc-step' symbol in
        // wasmplc.symbols order. generate_sfc_bridge below enumerates the
        // SAME list, which is what keeps the two views aligned.
        let kind = if state.contains("__step_list[") {
            "sfc-step"
        } else {
            "sfc-action"
        };
        let mut f = Field::new();
        f.insert("path".into(), Value::from(path));
        f.insert("c_name".into(), Value::from(path.replace('.', "__")));
        f.insert("type".into(), Value::from("BOOL"));
        f.insert("flags".into(), strings(&[kind]));
        f.insert(
            "c_access".into(),
            Value::from(format!("{resource}__{instance}.{state}.value")),
        );
        fields.push(f);
    }
    fields
}

fn has_flag(f: &Field, flag: &str) -> bool {
    f.get("flags")
        .and_then(Value::as_array)
        .is_some_and(|flags| flags.iter().any(|x| x.as_str() == Some(flag)))
}

/// Writes gen_dir/sfc_bridge.c: the SFC MANUAL-MODE exports
/// (spec/debugging.md §2 tier 2, GRAPH-style sequencer manual mode).
///
/// - wasmplc_sfc_step_count() -> number of SFC steps (0 = no SFC; the
///   capability signal scan engine feature-detects).
/// - wasmplc_sfc_manual(enable) -> set/clear matiec's own __IEC_FORCE_FLAG
///   on every step's .X: while forced, matiec's generated __SET_VAR calls
///   are no-ops, so the chart HOLDS - matiec's force machinery doing
///   exactly what it was built for.
/// - wasmplc_sfc_set_step(idx, active) -> write .X.value directly (legal
///   while forced: the force bit only gates matiec's writes, not ours).
///   KNOWN LIMIT (pinned by test_sfc_manual_mode): matiec recaptures
///   prev_state from X at the TOP of every scan, so a between-scans write
///   can never look like a mid-scan edge - edge-qualified actions
///   (P/P1/P0) do NOT fire on manual moves; level-qualified ones
///   (N/S/R/timed) follow the forced step normally, and automatic edges
///   pulse again the moment manual mode is released.
///
/// Step idx = ordinal among the 'sfc-step' aux symbols, in symbol-table
/// order - both come from the same sfc_state_fields scan. Emitted
/// unconditionally (count 0 without SFC), like aux_bridge.
pub fn generate_sfc_bridge(gen_dir: &Path) -> Result<usize, GenerateError> {
    let variables_csv = gen_dir.join("VARIABLES.csv");
    let program_paths = parse_programs_section(&variables_csv)?;
    let variables_text = read_text(&variables_csv)?;
    let steps: Vec<Field> = sfc_state_fields(&variables_text, &program_paths)
        .into_iter()
        .filter(|f| has_flag(f, "sfc-step"))
        .collect();
    let base: Vec<&str> = steps
        .iter()
        .map(|f| {
            let access = text(f, "c_access");
            &access[..access.len() - ".value".len()]
        })
        .collect();

    let mut lines: Vec<String> = [
        "/* sfc_bridge.c - GENERATED by toolchain/matiec_aux.py. Do not edit by hand.",
        " * SFC sequencer manual mode (spec/debugging.md §2): hold via matiec's",
        " * own force flag, step writes while held. */",
        "#include <stdint.h>",
        "#include \"POUS.h\"",
        "",
        "#define WASMPLC_SFC_EXPORT(name) __attribute__((export_name(name), visibility(\"default\")))",
        "#ifndef __IEC_FORCE_FLAG",
        "#define __IEC_FORCE_FLAG 0x02",
        "#endif",
        "",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut owners: Vec<&str> = Vec::new();
    for f in &steps {
        let access = text(f, "c_access");
        let owner = access.split_once('.').map_or(access, |(owner, _)| owner); // RES0__INSTANCE0
        if !owners.contains(&owner) {
            owners.push(owner);
        }
    }
    // extern types: owner is resource__instance of a program instance; its
    // POU type is in the Programs section.
    let mut instance_types: IndexMap<String, &str> = IndexMap::new();
    for (path, pou) in &program_paths {
        let (resource, instance) = last_two_segments(path);
        instance_types.insert(format!("{resource}__{instance}"), pou.as_str());
    }
    for owner in owners {
        let pou = instance_types
            .get(owner)
            .expect("a step's owner is a program instance");
        lines.push(format!("extern {pou}_data__ {owner};"));
    }
    lines.extend([
        String::new(),
        format!(
            "WASMPLC_SFC_EXPORT(\"wasmplc_sfc_step_count\") uint32_t wasmplc_sfc_step_count(void) {{ return {}u; }}",
            steps.len()
        ),
        String::new(),
        "WASMPLC_SFC_EXPORT(\"wasmplc_sfc_manual\") void wasmplc_sfc_manual(uint32_t enable) {"
            .to_owned(),
    ]);
    for b in &base {
        lines.push(format!(
            "    if (enable) {b}.flags |= __IEC_FORCE_FLAG; else {b}.flags &= (uint8_t)~__IEC_FORCE_FLAG;"
        ));
    }
    lines.extend(
        [
            "}",
            "",
            "WASMPLC_SFC_EXPORT(\"wasmplc_sfc_set_step\") void wasmplc_sfc_set_step(uint32_t idx, uint32_t active) {",
            "    switch (idx) {",
        ]
        .map(str::to_owned),
    );
    for (i, b) in base.iter().enumerate() {
        lines.push(format!("    case {i}u: {b}.value = active ? 1 : 0; break;"));
    }
    lines.extend(["    default: break;", "    }", "}", ""].map(str::to_owned));
    std::fs::write(gen_dir.join("sfc_bridge.c"), lines.join("\n"))?;
    Ok(steps.len())
}

/// kind=VAR rows as (path, type), excluding anything matiec_retain already
/// claims (VAR RETAIN fields get their own region, not this one) and
/// matiec's SFC-internal step/transition/action state rows.
fn candidate_fields(variables_csv: &Path) -> std::io::Result<Vec<(String, String)>> {
    let retained_paths: Vec<String> = extract_retain_fields(variables_csv)?
        .iter()
        .map(|f| text(f, "path").to_owned())
        .collect();
    let mut fields = Vec::new();
    for line in splitlines(&read_text(variables_csv)?) {
        let line = strip(line);
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() < 7 {
            continue;
        }
        let (kind, path, access, iec, retain_flag) =
            (parts[1], parts[2], parts[3], parts[4], parts[6]);
        if SFC_INTERNAL_ACCESS
            .iter()
            .any(|marker| access.contains(marker))
        {
            continue;
        }
        if kind == "VAR" && retain_flag != "1" && !retained_paths.iter().any(|p| p == path) {
            fields.push((path.to_owned(), iec.to_owned()));
        }
    }
    Ok(fields)
}

/// Reads gen_dir/VARIABLES.csv, writes gen_dir/{aux_layout.h,
/// aux_bridge.c}. `source_text` is the full project source (for
/// user-defined FB interfaces); `matiec_lib` is matiec's lib/ dir (for
/// standard-library FB interfaces, e.g. TON). Returns (symbols, aux_size,
/// unwatched) -- symbols shaped for wasmplc.symbols, offsets relative to
/// the aux region; `unwatched` the variables that would be symbols but
/// have a type wasmplc-core/spec/abi.md §6 has no row for, or an array or
/// structure that says why.
pub fn generate_aux_bridge(
    gen_dir: &Path,
    source_text: &str,
    matiec_lib: &Path,
) -> Result<(Vec<Field>, u64, Vec<Unwatched>), GenerateError> {
    let variables_csv = gen_dir.join("VARIABLES.csv");
    if !variables_csv.exists() {
        return Err(SpecError::new(format!(
            "expected {} - did iec2c run?",
            variables_csv.display()
        ))
        .into());
    }

    let program_paths = parse_programs_section(&variables_csv)?;
    if program_paths.is_empty() {
        return Err(SpecError::new(format!(
            "no '// Programs' section found in {}",
            variables_csv.display()
        ))
        .into());
    }
    let variables_text = read_text(&variables_csv)?;
    let fb_instances = parse_fb_instance_rows(&variables_text, &program_paths);

    let mut lib_sources = Vec::new();
    for library in files_with_extension(matiec_lib, "txt")? {
        lib_sources.push(read_text(&library)?);
    }
    let mut sources: Vec<&str> = vec![source_text];
    sources.extend(lib_sources.iter().map(String::as_str));
    let fb_interfaces = parse_fb_interfaces(&sources);

    // (path, c_name, type, flags, c_access) per included field -- c_access
    // is the real C expression the bridge assigns from, computed once here
    // since it differs for a plain PROGRAM local vs. a nested FB member.
    let mut fields: Vec<Field> = Vec::new();
    let field = |path: &str, c_name: &str, iec: &str, flags: &[&str], c_access: String| {
        let mut f = Field::new();
        f.insert("path".into(), Value::from(path));
        f.insert("c_name".into(), Value::from(c_name));
        f.insert("type".into(), Value::from(iec));
        f.insert("flags".into(), strings(flags));
        f.insert("c_access".into(), Value::from(c_access));
        f
    };
    for (path, iec) in candidate_fields(&variables_csv)? {
        let (owner_path, field_name) = path
            .rsplit_once('.')
            .expect("matiec's VAR rows are dotted paths");
        let c_name = path.replace('.', "__");

        if !owner_path.contains('.') {
            // A CONFIGURATION-level VAR_GLOBAL (`CONFIG0.COUNTER` - a
            // globals.gvl variable, project_globals): matiec's own C
            // global, `CONFIG0__COUNTER`, an __IEC_<type>_t like every
            // other variable it wraps.
            let mut f = field(&path, &c_name, &iec, &[], format!("{c_name}.value"));
            f.insert("global".into(), Value::from(c_name.as_str()));
            fields.push(f);
            continue;
        }

        if program_paths.contains_key(owner_path) {
            let (resource, instance) = last_two_segments(owner_path);
            fields.push(field(
                &path,
                &c_name,
                &iec,
                &[],
                format!("{resource}__{instance}.{field_name}.value"),
            ));
            continue;
        }

        let Some(fb_type) = fb_instances.get(owner_path) else {
            continue; // not a PROGRAM local, not a known FB instance -- ignore defensively
        };
        let (grandparent, fb_field_name) = owner_path.rsplit_once('.').expect("a dotted path");
        if !program_paths.contains_key(grandparent) {
            continue; // FB nested inside another FB -- v0 unsupported, same boundary as matiec_retain
        }
        let (resource, instance) = last_two_segments(grandparent);

        let Some(interface) = fb_interfaces.get(&fb_type.to_uppercase()) else {
            continue; // unknown FB type (declaration not found in project or matiec lib) -- skip, don't guess
        };
        let field_upper = field_name.to_uppercase();
        let flags: &[&str] = if interface.inputs.contains(&field_upper) {
            &["input"]
        } else if interface.outputs.contains(&field_upper) {
            &["output"]
        } else {
            continue; // matiec's own private implementation field (e.g. TON's STATE) -- never expose
        };

        fields.push(field(
            &path,
            &c_name,
            &iec,
            flags,
            format!("{resource}__{instance}.{fb_field_name}.{field_name}.value"),
        ));
    }

    fields.extend(sfc_state_fields(&variables_text, &program_paths));

    // A type wasmplc-core/spec/abi.md §6 has no row for - an enumeration,
    // say - has no slot in the region. The variable compiles and runs
    // exactly the same; it just is not a symbol, so nothing can watch it.
    // It used to fail the whole build instead, for nothing more than a
    // local variable somebody declared.
    let has_layout = |f: &Field| iec_type(text(f, "type")).is_some();
    let mut unwatched: Vec<Unwatched> = fields
        .iter()
        .filter(|f| !has_layout(f))
        .map(|f| Unwatched {
            path: text(f, "path").to_owned(),
            iec_type: text(f, "type").to_owned(),
            why: None,
        })
        .collect();
    fields.retain(has_layout);

    // ARRAYS AND STRUCTURES, element by element: `G[2,1]`, `P.INN.A`. Each
    // adds whole, or - past what a runtime loads - not at all, said by name
    // rather than refusing a program that ran before they were watchable.
    let (groups, refused) = aggregate_groups(source_text, gen_dir, &program_paths)?;
    for (d, why) in refused {
        // Named where it is declared: no instance of it gets any element.
        unwatched.push(Unwatched {
            path: format!("{}.{} (line {})", d.pou.1, d.name, d.line),
            iec_type: d.type_text.clone(),
            why: Some(why),
        });
    }
    for (path, d, group) in groups {
        let mut with_group = fields.clone();
        with_group.extend(group.iter().cloned());
        if layout_fields(&with_group)?.1 > MAX_AUX_BYTES {
            unwatched.push(Unwatched {
                path,
                iec_type: d.type_text.clone(),
                why: Some(format!(
                    "{} values, past the {MAX_AUX_BYTES} bytes of live values \
                     a runtime loads",
                    group.len()
                )),
            });
            continue;
        }
        fields = with_group;
    }

    let (laid_out, aux_size) = layout_fields(&fields)?;

    let mut header_lines: Vec<String> = [
        "/* aux_layout.h - GENERATED by toolchain/matiec_aux.py. Do not edit by hand. */",
        "#ifndef WASMPLC_AUX_LAYOUT_H",
        "#define WASMPLC_AUX_LAYOUT_H",
        "#include <stdint.h>",
        "",
        "typedef struct {",
    ]
    .map(str::to_owned)
    .to_vec();
    for f in &laid_out {
        header_lines.push(format!("    {}", c_field(f)));
    }
    header_lines.extend([
        format!("}} aux_t; /* {aux_size} bytes */"),
        String::new(),
        "#endif".to_owned(),
    ]);
    std::fs::write(gen_dir.join("aux_layout.h"), header_lines.join("\n") + "\n")?;

    // Every field's owner is ultimately a top-level PROGRAM instance global
    // (FB members are nested struct fields within it, not separate
    // externs) -- one extern per distinct instance actually referenced.
    let mut instance_externs: IndexMap<(String, String), String> = IndexMap::new();
    let mut global_externs: IndexMap<String, String> = IndexMap::new();
    let mut element_externs: Vec<String> = Vec::new();
    let program_type = |program_path: &str| {
        program_paths
            .get(program_path)
            .cloned()
            .expect("a field's program is a program instance")
    };
    for f in &laid_out {
        if f.contains_key("global") {
            global_externs.insert(text(f, "global").to_owned(), text(f, "type").to_owned());
            continue;
        }
        if let Some(extern_declaration) = truthy_text(f, "extern") {
            if !element_externs.iter().any(|e| e == extern_declaration) {
                element_externs.push(extern_declaration.to_owned());
            }
            continue;
        }
        if let Some(program) = truthy_text(f, "program") {
            let (resource, instance) = last_two_segments(program);
            instance_externs.insert(
                (resource.to_owned(), instance.to_owned()),
                program_type(program),
            );
            continue;
        }
        let path = text(f, "path");
        let owner_path = path.rsplit_once('.').map_or(path, |(owner, _)| owner);
        let program_path = if program_paths.contains_key(owner_path) {
            owner_path
        } else {
            owner_path.rsplit_once('.').map_or(owner_path, |(p, _)| p)
        };
        let (resource, instance) = last_two_segments(program_path);
        instance_externs.insert(
            (resource.to_owned(), instance.to_owned()),
            program_type(program_path),
        );
    }

    let mut bridge_lines: Vec<String> = vec![
        "/* aux_bridge.c - GENERATED by toolchain/matiec_aux.py. Do not edit by hand. */".into(),
        "#include \"aux_layout.h\"".into(),
        "#include \"POUS.h\"".into(),
        VALUES_INCLUDE.into(),
    ];
    bridge_lines.extend(offset_asserts("aux_t", &laid_out));
    bridge_lines.push(String::new());
    let mut sorted_instances: Vec<_> = instance_externs.into_iter().collect();
    sorted_instances.sort();
    for ((resource, instance), pou_type) in sorted_instances {
        bridge_lines.push(format!("extern {pou_type}_data__ {resource}__{instance};"));
    }
    for (name, iec) in &global_externs {
        bridge_lines.push(format!("extern __IEC_{iec}_t {name};"));
    }
    bridge_lines.extend(element_externs);

    // The fields that meet [lo, hi) of the region - the window the host
    // reads (aux_window, wasmplc-core/spec/abi.md §5a), or all of it.
    // Entered at the first of them - found in a table of the fields'
    // offsets - and left at the first past hi, the copies in offset order
    // falling through: a small window runs only its own fields' code, where
    // a test before every field would run them all (on an ESP32-S3, code
    // run from flash costs by its length). The one copy of each field: a
    // second function for the whole region made matiec's `structs` 77 KB
    // bigger on the ESP32-S3, past what the board's serial deploy takes.
    bridge_lines.push(String::new());
    let number = |f: &Field, key: &str| f.get(key).and_then(Value::as_u64).unwrap_or_default();
    let mut ordered: Vec<&Field> = laid_out.iter().collect();
    ordered.sort_by_key(|f| number(f, "offset"));
    let table_size = ordered.len().max(1);
    let (starts, ends) = if ordered.is_empty() {
        ("0".to_owned(), "0".to_owned())
    } else {
        (
            ordered
                .iter()
                .map(|f| number(f, "offset").to_string())
                .collect::<Vec<_>>()
                .join(", "),
            ordered
                .iter()
                .map(|f| (number(f, "offset") + number(f, "size")).to_string())
                .collect::<Vec<_>>()
                .join(", "),
        )
    };
    bridge_lines.extend([
        format!("static const unsigned short WASMPLC_AUX_AT[{table_size}] = {{{starts}}};"),
        format!("static const unsigned short WASMPLC_AUX_END[{table_size}] = {{{ends}}};"),
        "void wasmplc_aux_backup_window(aux_t *AUX, unsigned lo, unsigned hi) {".to_owned(),
        format!("    unsigned a = 0, b = {}u;", ordered.len()),
        "    /* The first field that ends past lo. */".to_owned(),
        "    while (a < b) {".to_owned(),
        "        unsigned m = a + (b - a) / 2;".to_owned(),
        "        if (WASMPLC_AUX_END[m] <= lo) a = m + 1; else b = m;".to_owned(),
        "    }".to_owned(),
        "    (void)AUX; (void)WASMPLC_AUX_AT;".to_owned(),
        "    switch (a) {".to_owned(),
    ]);
    for (i, f) in ordered.iter().enumerate() {
        bridge_lines.extend([
            format!("    case {i}u:"),
            format!("        if (WASMPLC_AUX_AT[{i}] >= hi) return;"),
            format!(
                "        {}",
                copy_out(
                    text(f, "type"),
                    &format!("AUX->{}", text(f, "c_name")),
                    text(f, "c_access")
                )
            ),
            "        /* fall through */".to_owned(),
        ]);
    }
    bridge_lines.extend(["    default: break;", "    }", "}", ""].map(str::to_owned));
    // A chart's own state is not a variable anyone writes - manual mode
    // moves a chart (spec/debugging.md §2) - so it has no case, and is
    // refused like an offset that holds nothing.
    let types: IndexMap<&str, &str> = laid_out
        .iter()
        .map(|f| (text(f, "c_name"), text(f, "type")))
        .collect();
    let is_chart_state = |f: &Field| {
        f.get("flags")
            .and_then(Value::as_array)
            .is_some_and(|flags| {
                flags
                    .iter()
                    .any(|x| x.as_str().is_some_and(|s| s.starts_with("sfc-")))
            })
    };
    let write_fields: Vec<(u64, String, String)> = laid_out
        .iter()
        .filter(|f| !is_chart_state(f))
        .map(|f| {
            (
                number(f, "offset"),
                text(f, "c_name").to_owned(),
                text(f, "c_access").to_owned(),
            )
        })
        .collect();
    let store = |c_name: &str, access: &str, region_field: &str| {
        copy_in(
            types.get(c_name).copied().unwrap_or_default(),
            access,
            region_field,
        )
    };
    bridge_lines.extend(write_function(
        "wasmplc_aux_write",
        "aux_t",
        "AUX",
        &write_fields,
        Some(&store),
    ));
    std::fs::write(gen_dir.join("aux_bridge.c"), bridge_lines.join("\n"))?;

    let symbols = laid_out
        .iter()
        .map(|f| {
            let mut symbol = Field::new();
            for key in ["path", "type", "offset", "size"] {
                symbol.insert(key.into(), f.get(key).cloned().unwrap_or(Value::Null));
            }
            let mut flags: Vec<Value> = f
                .get("flags")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            flags.push(Value::from("aux"));
            symbol.insert("flags".into(), Value::Array(flags));
            if let Some(of) = f
                .get("of")
                .filter(|of| crate::matiec_retain::value_is_truthy(of))
            {
                symbol.insert("of".into(), of.clone());
            }
            symbol
        })
        .collect();
    Ok((symbols, aux_size, unwatched))
}
