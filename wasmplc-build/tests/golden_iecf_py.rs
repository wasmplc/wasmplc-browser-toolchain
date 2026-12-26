//! iecf_module and py_tasks against what their Python did on a real
//! corpus - every call the Python made while the examples were built and
//! the targeted Python tests ran, and hand-made edge cases - while the
//! port is checked:
//!
//!     WASMPLC_GOLDEN_DIR=<dir> cargo test -p wasmplc-toolchain \
//!         --test golden_iecf_py -- --ignored --nocapture
//!
//! `<dir>/<module>/calls.jsonl` is one call a line: its arguments (a file
//! argument with what it held, by the sha256 of its bytes in
//! `<dir>/<module>/blobs/`), and what the Python returned (`result`,
//! `result_repr`) or raised (`error_type`, `error`), plus what it read and
//! wrote in a directory (`files`, `layout_h`, `written`, `header`).
//! Ignored by default because the golden files are made by the Python,
//! outside the repository; asked for, a missing directory fails.
//!
//! A syntax error's text is Ruff's where CPython's differs (py_tasks'
//! module doc): those cases are counted apart, as "syntax wording", with
//! whether the line agrees; every other case must match byte for byte.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use wasmplc_modkit::python_text::{python_repr, str_repr};
use wasmplc_toolchain::iecf_module::{self, DebugFile};
use wasmplc_toolchain::py_tasks::{
    self, BridgeOptions, PyLib, PyTask, PyTasksError, RetainBinding, RetainDefault,
};

struct Golden {
    dir: PathBuf,
}

impl Golden {
    fn blob(&self, hash: &str) -> Vec<u8> {
        std::fs::read(self.dir.join("blobs").join(hash))
            .unwrap_or_else(|e| panic!("blob {hash}: {e}"))
    }
}

fn cases(module: &str) -> (Golden, Vec<Map<String, Value>>) {
    let directory = std::env::var("WASMPLC_GOLDEN_DIR")
        .expect("set WASMPLC_GOLDEN_DIR to the directory of the Python's golden cases");
    let dir = PathBuf::from(directory).join(module);
    let text =
        std::fs::read_to_string(dir.join("calls.jsonl")).unwrap_or_else(|e| panic!("{dir:?}: {e}"));
    let cases = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).expect("a JSON line"))
        .map(|v| v.as_object().expect("a call").clone())
        .collect();
    (Golden { dir }, cases)
}

/// The recorder's encoding of a Python value, as plain JSON: a dict an
/// object (its keys as text), a tuple, list or set an array, a path its
/// text.
fn plain(v: &Value) -> Value {
    match v {
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Object(o) => {
            if let Some(pairs) = o.get("__dict__") {
                let mut m = Map::new();
                for pair in pairs.as_array().unwrap() {
                    let key = match plain(&pair[0]) {
                        Value::String(s) => s,
                        other => python_repr(&other),
                    };
                    m.insert(key, plain(&pair[1]));
                }
                Value::Object(m)
            } else if let Some(items) = o.get("__tuple__").or_else(|| o.get("__set__")) {
                plain(items)
            } else if let Some(p) = o.get("__path__") {
                p.clone()
            } else if let Some(n) = o.get("__bigint__") {
                Value::String(format!("bigint:{}", n.as_str().unwrap()))
            } else {
                Value::Object(o.clone())
            }
        }
        other => other.clone(),
    }
}

/// Files recreated for one call: a recorded path to where it is now.
struct Replay {
    root: tempfile::TempDir,
    paths: BTreeMap<String, PathBuf>,
}

impl Replay {
    fn new() -> Replay {
        Replay {
            root: tempfile::tempdir().unwrap(),
            paths: BTreeMap::new(),
        }
    }

    /// A recorded path argument, recreated: a file with what it held, in a
    /// folder of its own so that names may repeat.
    fn path(&mut self, golden: &Golden, v: &Value) -> PathBuf {
        let o = v.as_object().expect("a path");
        let original = o["__path__"].as_str().unwrap().to_owned();
        if let Some(p) = self.paths.get(&original) {
            return p.clone();
        }
        let folder = self.root.path().join(self.paths.len().to_string());
        std::fs::create_dir_all(&folder).unwrap();
        let name = Path::new(&original).file_name().unwrap();
        let p = folder.join(name);
        if let Some(hash) = o.get("blob").and_then(Value::as_str) {
            std::fs::write(&p, golden.blob(hash)).unwrap();
        } else {
            std::fs::create_dir_all(&p).unwrap();
        }
        self.paths.insert(original, p.clone());
        p
    }

    /// A path the Rust gave, as the Python had it.
    fn original(&self, p: &Path) -> String {
        self.paths
            .iter()
            .find(|(_, now)| now.as_path() == p)
            .map(|(was, _)| was.clone())
            .unwrap_or_else(|| p.display().to_string())
    }
}

/// What the Python said: Ok(result) or Err((type, message)).
fn python_said(case: &Map<String, Value>) -> Result<&Value, (String, String)> {
    match case.get("error_type") {
        Some(t) => Err((
            t.as_str().unwrap().to_owned(),
            case["error"].as_str().unwrap().to_owned(),
        )),
        None => Ok(&case["result"]),
    }
}

fn rust_error(e: &PyTasksError) -> (String, String) {
    let kind = match e {
        PyTasksError::Spec(_) => "SpecError".to_owned(),
        PyTasksError::Syntax(_) => "SyntaxError".to_owned(),
        PyTasksError::Uncaught(x) => x.type_name.clone(),
        PyTasksError::Io(_) => "OSError".to_owned(),
    };
    (kind, e.to_string())
}

/// A call's outcome: Ok(result) or Err((type, message)).
type Said = Result<String, (String, String)>;

#[derive(Default)]
struct Tally {
    matched: usize,
    syntax_wording: usize,
    syntax_same_line: usize,
    wording: Vec<String>,
    mismatches: Vec<String>,
    by_function: BTreeMap<String, usize>,
}

/// `({file}, line {n})` at the end of a syntax error's text.
fn syntax_line(message: &str) -> Option<String> {
    let at = message.rfind(", line ")?;
    Some(message[at..].trim_end_matches(')').to_owned())
}

fn is_syntax(kind: &str, message: &str) -> bool {
    matches!(kind, "SyntaxError" | "IndentationError" | "TabError")
        || message.contains(": Python syntax error: ")
}

impl Tally {
    fn compare(
        &mut self,
        what: String,
        expected: Result<String, (String, String)>,
        got: Result<String, (String, String)>,
    ) {
        let function = what.split('#').next().unwrap_or_default().to_owned();
        *self.by_function.entry(function).or_default() += 1;
        if expected == got {
            self.matched += 1;
            return;
        }
        if let (Err((ek, em)), Err((gk, gm))) = (&expected, &got) {
            let kinds_agree = is_syntax(ek, em) && gk == "SyntaxError"
                || ek == gk
                    && em.contains(": Python syntax error: ")
                    && gm.contains(": Python syntax error: ");
            if kinds_agree && is_syntax(ek, em) {
                self.syntax_wording += 1;
                let same_line = syntax_line(em) == syntax_line(gm);
                if same_line {
                    self.syntax_same_line += 1;
                }
                self.wording.push(format!(
                    "{what}\n    python: {em}\n    rust:   {gm}{}",
                    if same_line {
                        ""
                    } else {
                        "\n    (line differs)"
                    }
                ));
                return;
            }
        }
        self.mismatches.push(format!(
            "{what}\n    python: {expected:?}\n    rust:   {got:?}"
        ));
    }

    fn report(&self, module: &str) {
        println!(
            "{module}: {} matched, {} syntax wording ({} on the same line), {} mismatched",
            self.matched,
            self.syntax_wording,
            self.syntax_same_line,
            self.mismatches.len()
        );
        println!("  calls by function: {:?}", self.by_function);
        if std::env::var("GOLDEN_SHOW_WORDING").is_ok() {
            for w in &self.wording {
                println!("WORDING {w}");
            }
        }
        for m in &self.mismatches {
            println!("MISMATCH {m}");
        }
        assert!(
            self.mismatches.is_empty(),
            "{} mismatches",
            self.mismatches.len()
        );
    }
}

fn arg<'a>(case: &'a Map<String, Value>, index: usize, name: &str) -> Option<&'a Value> {
    case["args"]
        .as_array()
        .unwrap()
        .get(index)
        .or_else(|| {
            case["kwargs"]["__dict__"]
                .as_array()
                .unwrap()
                .iter()
                .find(|pair| pair[0] == name)
                .map(|pair| &pair[1])
        })
        .filter(|v| !v.is_null())
}

fn text(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn iecf_module_matches_the_python() {
    let (golden, cases) = cases("iecf_module");
    let mut tally = Tally::default();
    for (i, case) in cases.iter().enumerate() {
        let function = case["fn"].as_str().unwrap();
        let what = format!("{function}#{i}");
        let expected = python_said(case).map(|r| text(&plain(r)));
        let spec = |e: iecf_module::SpecError| ("SpecError".to_owned(), e.to_string());
        let got: Result<String, (String, String)> = match function {
            "image_sizes" => iecf_module::image_sizes(&plain(&case["args"][0]))
                .map(|s| text(&serde_json::json!({"I": s.input, "Q": s.output, "M": s.memory})))
                .map_err(spec),
            "hierarchical_addresses" => {
                iecf_module::hierarchical_addresses(&plain(&case["args"][0]))
                    .map(|a| text(&Value::from(a)))
                    .map_err(spec)
            }
            "parse_tasks" => iecf_module::parse_tasks(&plain(&case["args"][0]))
                .map(|t| text(&Value::Array(t.iter().map(|t| t.to_value()).collect())))
                .map_err(spec),
            "generate" => {
                let dir = tempfile::tempdir().unwrap();
                for (name, hash) in case["files"].as_object().unwrap() {
                    std::fs::write(dir.path().join(name), golden.blob(hash.as_str().unwrap()))
                        .unwrap();
                }
                let py_tasks: Option<Vec<String>> = arg(case, 1, "py_tasks").map(|v| {
                    plain(v)
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_owned())
                        .collect()
                });
                let py_retain: Option<Vec<Value>> =
                    arg(case, 2, "py_retain").map(|v| plain(v).as_array().unwrap().clone());
                let debug_map: Option<Vec<DebugFile>> = arg(case, 3, "debug_map").map(|v| {
                    plain(v)
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|row| DebugFile {
                            name: row[0].as_str().unwrap().to_owned(),
                            first_line: row[1].as_i64().unwrap(),
                            line_count: row[2].as_i64().unwrap(),
                        })
                        .collect()
                });
                let got = iecf_module::generate(
                    dir.path(),
                    py_tasks.as_deref(),
                    py_retain.as_deref(),
                    debug_map.as_deref(),
                );
                match got {
                    Ok(layout) => {
                        let header = std::fs::read(dir.path().join("iecf_layout.h")).unwrap();
                        let want = golden.blob(case["layout_h"].as_str().unwrap());
                        if header != want {
                            tally
                                .mismatches
                                .push(format!("{what}: iecf_layout.h differs"));
                        }
                        Ok(text(&layout.to_value()))
                    }
                    Err(iecf_module::GenerateError::Spec(e)) => Err(spec(e)),
                    Err(e) => Err(("OSError".into(), e.to_string())),
                }
            }
            other => panic!("no such function {other}"),
        };
        tally.compare(what, expected, got);
    }
    tally.report("iecf_module");
}

fn default_of(v: &Value) -> RetainDefault {
    match plain(v) {
        Value::Bool(b) => RetainDefault::Bool(b),
        Value::Number(n) if n.is_f64() => RetainDefault::Float(n.as_f64().unwrap()),
        Value::Number(n) => RetainDefault::Int(py_tasks::PyInt::from_i64(n.as_i64().unwrap())),
        Value::String(s) if s.starts_with("bigint:") => {
            // Through a literal: a whole number of any size.
            let source = format!("RETAIN = {{'k': ('LINT', {})}}\n", &s[7..]);
            let dir = tempfile::tempdir().unwrap();
            let f = dir.path().join("big.py");
            std::fs::write(&f, source).unwrap();
            py_tasks::parse_retain_decl(&f).unwrap().remove(0).default
        }
        other => panic!("default {other}"),
    }
}

fn py_task_list(golden: &Golden, replay: &mut Replay, v: &Value) -> Vec<PyTask> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|t| {
            let pairs = t["__dict__"].as_array().unwrap();
            let field = |k: &str| &pairs.iter().find(|p| p[0] == k).unwrap()[1];
            PyTask {
                task: field("task").as_str().unwrap().to_owned(),
                instance: field("instance").as_str().unwrap().to_owned(),
                interval_us: field("interval_us").as_i64().unwrap(),
                file: replay.path(golden, field("file")),
            }
        })
        .collect()
}

fn retain_decl_repr(d: &py_tasks::RetainDecl) -> String {
    format!(
        "{{'key': {}, 'type': {}, 'default': {}}}",
        str_repr(&d.key),
        str_repr(&d.iec_type),
        d.default.repr()
    )
}

fn set_text(items: impl IntoIterator<Item = String>) -> String {
    let set: BTreeSet<String> = items.into_iter().collect();
    text(&Value::from(set.into_iter().collect::<Vec<_>>()))
}

#[test]
#[ignore = "reads the Python's golden cases: set WASMPLC_GOLDEN_DIR"]
fn py_tasks_matches_the_python() {
    let (golden, cases) = cases("py_tasks");
    let mut tally = Tally::default();
    for (i, case) in cases.iter().enumerate() {
        let function = case["fn"].as_str().unwrap();
        let what = format!("{function}#{i}");
        let mut replay = Replay::new();
        let args = case["args"].as_array().unwrap();
        let repr_said =
            || python_said(case).map(|_| case["result_repr"].as_str().unwrap().to_owned());
        let json_said = || python_said(case).map(|r| text(&plain(r)));
        let err = |e: PyTasksError| rust_error(&e);
        let (expected, got): (Said, Said) = match function {
            "check_scan_contract" | "check_library_contract" => {
                let f = replay.path(&golden, &args[0]);
                let r = if function == "check_scan_contract" {
                    py_tasks::check_scan_contract(&f)
                } else {
                    py_tasks::check_library_contract(&f)
                };
                (json_said(), r.map(|_| "null".to_owned()).map_err(err))
            }
            "declares_scan" => {
                let f = replay.path(&golden, &args[0]);
                (
                    json_said(),
                    py_tasks::declares_scan(&f)
                        .map(|b| text(&Value::from(b)))
                        .map_err(err),
                )
            }
            "imports_with_lines" => {
                let f = replay.path(&golden, &args[0]);
                let r = py_tasks::imports_with_lines(&f).map(|v| {
                    let parts: Vec<String> = v
                        .iter()
                        .map(|(n, l)| format!("({}, {l})", str_repr(n)))
                        .collect();
                    format!("[{}]", parts.join(", "))
                });
                (repr_said(), r.map_err(err))
            }
            "imported_modules" => {
                let f = replay.path(&golden, &args[0]);
                let expected = python_said(case).map(|r| {
                    set_text(
                        plain(r)
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|s| s.as_str().unwrap().to_owned()),
                    )
                });
                (
                    expected,
                    py_tasks::imported_modules(&f).map(set_text).map_err(err),
                )
            }
            "vm_modules" => {
                let dir = tempfile::tempdir().unwrap();
                if let Some(hash) = case.get("header").and_then(Value::as_str) {
                    std::fs::create_dir_all(dir.path().join("genhdr")).unwrap();
                    std::fs::write(dir.path().join("genhdr/moduledefs.h"), golden.blob(hash))
                        .unwrap();
                }
                let expected = python_said(case).map(|r| match plain(r) {
                    Value::Null => "null".to_owned(),
                    v => set_text(
                        v.as_array()
                            .unwrap()
                            .iter()
                            .map(|s| s.as_str().unwrap().to_owned()),
                    ),
                });
                let got = Ok(match py_tasks::vm_modules(dir.path()) {
                    None => "null".to_owned(),
                    Some(s) => set_text(s),
                });
                (expected, got)
            }
            "check_imports" => {
                let files: Vec<PathBuf> = args[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| replay.path(&golden, p))
                    .collect();
                let strings = |v: &Value| -> BTreeSet<String> {
                    plain(v)
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|s| s.as_str().unwrap().to_owned())
                        .collect()
                };
                let r = py_tasks::check_imports(&files, &strings(&args[1]), &strings(&args[2]));
                (json_said(), r.map(|_| "null".to_owned()).map_err(err))
            }
            "order_libraries" => {
                let files: Vec<PathBuf> = args[0]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| replay.path(&golden, p))
                    .collect();
                let r = py_tasks::order_libraries(&files).map(|o| {
                    text(&Value::from(
                        o.iter().map(|p| replay.original(p)).collect::<Vec<_>>(),
                    ))
                });
                (json_said(), r.map_err(err))
            }
            "lint_missing_globals" => {
                let f = replay.path(&golden, &args[0]);
                (
                    json_said(),
                    py_tasks::lint_missing_globals(&f)
                        .map(|w| text(&Value::from(w)))
                        .map_err(err),
                )
            }
            "parse_retain_decl" => {
                let f = replay.path(&golden, &args[0]);
                let r = py_tasks::parse_retain_decl(&f).map(|d| {
                    format!(
                        "[{}]",
                        d.iter()
                            .map(retain_decl_repr)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                });
                (repr_said(), r.map_err(err))
            }
            "collect_retain_fields" => {
                let tasks = py_task_list(&golden, &mut replay, &args[0]);
                let r = py_tasks::collect_retain_fields(&tasks, args[1].as_str().unwrap(), args[2].as_str().unwrap())
                    .map(|fields| {
                        let parts: Vec<String> = fields
                            .iter()
                            .map(|f| {
                                format!(
                                    "{{'path': {}, 'c_name': {}, 'type': {}, 'key': {}, 'default': {}}}",
                                    str_repr(&f.path),
                                    str_repr(&f.c_name),
                                    str_repr(&f.iec_type),
                                    str_repr(&f.key),
                                    f.default.repr()
                                )
                            })
                            .collect();
                        format!("[{}]", parts.join(", "))
                    });
                (repr_said(), r.map_err(err))
            }
            "partition_config" => {
                let files: Vec<PathBuf> = args[1]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| replay.path(&golden, p))
                    .collect();
                let r = py_tasks::partition_config(&plain(&args[0]), &files).map(|(model, tasks)| {
                    let tasks: Vec<Value> = tasks
                        .iter()
                        .map(|t| {
                            serde_json::json!({"task": t.task, "instance": t.instance,
                                               "interval_us": t.interval_us, "file": replay.original(&t.file)})
                        })
                        .collect();
                    text(&Value::Array(vec![model, Value::Array(tasks)]))
                });
                (json_said(), r.map_err(err))
            }
            "run_mpy_cross" => {
                let mpy_cross = PathBuf::from(args[0]["__path__"].as_str().unwrap());
                let f = replay.path(&golden, &args[1]);
                let out = replay.root.path().join("out.mpy");
                let expected =
                    python_said(case).map(|r| r["__bytes__"].as_str().unwrap().to_owned());
                let got = py_tasks::run_mpy_cross(&mpy_cross, &f, &out)
                    .map_err(err)
                    .map(|bytes| {
                        use sha2::{Digest, Sha256};
                        format!("{:x}", Sha256::digest(&bytes))
                    });
                (expected, got)
            }
            "idle_pou_text" => (
                json_said(),
                Ok(text(&Value::from(py_tasks::idle_pou_text()))),
            ),
            "generate_py_bridge" => {
                let gen_dir = tempfile::tempdir().unwrap();
                let tasks = py_task_list(&golden, &mut replay, &args[1]);
                let blobs = |v: Option<&Value>| -> Vec<Vec<u8>> {
                    v.map(|v| {
                        v.as_array()
                            .unwrap()
                            .iter()
                            .map(|b| golden.blob(b["__bytes__"].as_str().unwrap()))
                            .collect()
                    })
                    .unwrap_or_default()
                };
                let mpy_blobs = blobs(Some(&args[2]));
                let pi_symbols: Vec<Map<String, Value>> = plain(&args[3])
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_object().unwrap().clone())
                    .collect();
                let retain_bindings: Vec<RetainBinding> = arg(case, 7, "retain_bindings")
                    .map(|v| {
                        v.as_array()
                            .unwrap()
                            .iter()
                            .map(|r| {
                                let pairs = r["__dict__"].as_array().unwrap();
                                let field = |k: &str| &pairs.iter().find(|p| p[0] == k).unwrap()[1];
                                RetainBinding {
                                    key: field("key").as_str().unwrap().to_owned(),
                                    iec_type: field("type").as_str().unwrap().to_owned(),
                                    default: default_of(field("default")),
                                    offset: field("offset").as_i64().unwrap(),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let gate_divisors: BTreeMap<String, i64> = arg(case, 8, "gate_divisors")
                    .map(|v| {
                        plain(v)
                            .as_object()
                            .unwrap()
                            .iter()
                            .map(|(k, d)| (k.clone(), d.as_i64().unwrap()))
                            .collect()
                    })
                    .unwrap_or_default();
                let py_libs: Vec<PyLib> = arg(case, 9, "py_libs")
                    .map(|v| {
                        v.as_array()
                            .unwrap()
                            .iter()
                            .map(|l| {
                                let pairs = l["__dict__"].as_array().unwrap();
                                let field = |k: &str| &pairs.iter().find(|p| p[0] == k).unwrap()[1];
                                PyLib {
                                    module: field("module").as_str().unwrap().to_owned(),
                                    file: replay.path(&golden, field("file")),
                                }
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let lib_blobs = blobs(arg(case, 10, "lib_blobs"));
                let options = BridgeOptions {
                    heap_kb: arg(case, 6, "heap_kb").map_or(48, |v| v.as_i64().unwrap()),
                    retain_bindings: &retain_bindings,
                    gate_divisors: &gate_divisors,
                    py_libs: &py_libs,
                    lib_blobs: &lib_blobs,
                };
                let r = py_tasks::generate_py_bridge(
                    gen_dir.path(),
                    &tasks,
                    &mpy_blobs,
                    &pi_symbols,
                    arg(case, 4, "common_ticktime_us")
                        .unwrap()
                        .as_i64()
                        .unwrap(),
                    arg(case, 5, "n_iec_tasks").unwrap().as_u64().unwrap() as usize,
                    &options,
                );
                if let (Ok(_), Some(written)) = (&r, case.get("written")) {
                    for (name, hash) in written.as_object().unwrap() {
                        let got = std::fs::read(gen_dir.path().join(name)).unwrap();
                        if got != golden.blob(hash.as_str().unwrap()) {
                            tally.mismatches.push(format!("{what}: {name} differs"));
                        }
                    }
                }
                let got = r
                    .map(|(meta, skipped)| {
                        let meta: Vec<Value> = meta
                            .iter()
                            .map(|m| serde_json::json!({"name": m.name, "interval_us": m.interval_us, "divisor": m.divisor}))
                            .collect();
                        text(&Value::Array(vec![Value::Array(meta), Value::from(skipped)]))
                    })
                    .map_err(err);
                (json_said(), got)
            }
            other => panic!("no such function {other}"),
        };
        tally.compare(what, expected, got);
    }
    tally.report("py_tasks");
}
