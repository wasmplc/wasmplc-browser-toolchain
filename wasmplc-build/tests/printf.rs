//! test_printf.py, ported: wasmplc-toolchain/modkit/printf/ (musl's vsnprintf,
//! for a program module with no C library) against this machine's C
//! library, format by format, value by value.
//!
//! matiec formats every *_TO_STRING through iec_lib_snprintf (the glue):
//! "%.10g" for a REAL, "%lld" / "%llu" / "16#%llx" for integers, "%2.2d",
//! "%09.6f" and "%g" in TIME/DATE/TOD/DT. The vendored code is compiled to
//! wasm32 exactly the way the build compiles it into a module - same
//! compiler, flags and per-file headers (`build::compile_wasm`) - run
//! under Node, and every result compared with glibc's snprintf. glibc and
//! musl both print the exact decimal value rounded correctly, so a correct
//! build agrees with it to the last character; any difference is a fault
//! in the vendoring (the long double -> double change, or a shim).
//!
//! The cases are drawn as the Python drew them - the same kinds, counts
//! and ranges - from a seeded generator of this file's own (Python's
//! Mersenne Twister is not reproduced: the values differ, their spread
//! does not).

mod support;

use std::collections::BTreeMap;
use std::ffi::CString;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use support::toolchain_dir;
use wasmplc_toolchain::build::{compile_wasm, CompileOptions};
use wasmplc_toolchain::graphical::node_executable;

const BUF: usize = 512;

fn harness_c() -> String {
    format!(
        r#"
#include <stdarg.h>
#include <stddef.h>
int vsnprintf(char *, size_t, const char *, va_list);
static char fmt[64];
static char out[{BUF}];
static int run(const char *f, ...)
{{
    va_list ap;
    int n;
    va_start(ap, f);
    n = vsnprintf(out, sizeof out, f, ap);
    va_end(ap);
    return n;
}}
__attribute__((export_name("fmt_buf"))) char *fmt_buf(void) {{ return fmt; }}
__attribute__((export_name("out_buf"))) char *out_buf(void) {{ return out; }}
__attribute__((export_name("fmt_f64"))) int fmt_f64(double x) {{ return run(fmt, x); }}
__attribute__((export_name("fmt_i64"))) int fmt_i64(long long x) {{ return run(fmt, x); }}
__attribute__((export_name("fmt_i32"))) int fmt_i32(int x) {{ return run(fmt, x); }}
"#
    )
}

const RUNNER_JS: &str = r#"
const fs = require('fs');
const [wasmPath, casesPath] = process.argv.slice(2);
const cases = JSON.parse(fs.readFileSync(casesPath, 'utf8'));
const instance = new WebAssembly.Instance(new WebAssembly.Module(fs.readFileSync(wasmPath)), {});
const e = instance.exports;
const mem = () => new Uint8Array(e.memory.buffer);
const enc = new TextEncoder(), dec = new TextDecoder();
const out = [];
for (const [kind, fmt, value] of cases) {
  const f = enc.encode(fmt + '\0');
  mem().set(f, e.fmt_buf());
  let n;
  if (kind === 'f64') {
    const dv = new DataView(new ArrayBuffer(8));
    dv.setBigUint64(0, BigInt(value), true);
    n = e.fmt_f64(dv.getFloat64(0, true));
  } else if (kind === 'i64') {
    n = e.fmt_i64(BigInt.asIntN(64, BigInt(value)));
  } else {
    n = e.fmt_i32(Number(value));
  }
  const p = e.out_buf();
  const m = mem();
  let end = p;
  while (m[end] !== 0) end++;
  out.push([n, dec.decode(m.slice(p, end))]);
}
process.stdout.write(JSON.stringify(out));
"#;

/// What a case formats: a double's bits, a 64-bit integer's (unsigned),
/// a 32-bit one's.
#[derive(Clone, Copy, Debug)]
enum Kind {
    F64,
    I64,
    I32,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::F64 => "f64",
            Kind::I64 => "i64",
            Kind::I32 => "i32",
        }
    }
}

/// glibc's snprintf of one case: [returned length, text].
fn reference(kind: Kind, fmt: &str, value: u64) -> (i64, String) {
    let mut buf = vec![0u8; BUF];
    let fmt = CString::new(fmt).unwrap();
    let buf_ptr = buf.as_mut_ptr() as *mut libc::c_char;
    // SAFETY: the buffer is BUF bytes and snprintf is told so; each format
    // takes exactly the one argument of the type given.
    let n = unsafe {
        match kind {
            Kind::F64 => libc::snprintf(buf_ptr, BUF, fmt.as_ptr(), f64::from_bits(value)),
            Kind::I64 => libc::snprintf(buf_ptr, BUF, fmt.as_ptr(), value as libc::c_longlong),
            Kind::I32 => libc::snprintf(buf_ptr, BUF, fmt.as_ptr(), value as u32 as libc::c_int),
        }
    };
    let end = buf.iter().position(|&b| b == 0).unwrap_or(BUF);
    (
        i64::from(n),
        String::from_utf8(buf[..end].to_vec()).expect("ASCII"),
    )
}

/// A seeded generator (splitmix64): the cases are the same on every run.
struct Random(u64);

impl Random {
    fn bits64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// [0, 1), 53 bits, as Python's random().
    fn unit(&mut self) -> f64 {
        (self.bits64() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn uniform(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.unit()
    }

    /// An integer in [low, high], both included, as Python's randint.
    fn randint(&mut self, low: i64, high: i64) -> i64 {
        let span = (high - low + 1) as u64;
        low + (self.bits64() % span) as i64
    }
}

/// Python's `round(x, digits)`: the decimal nearest x at that many digits,
/// read back.
fn round_to(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap()
}

fn cases() -> Vec<(Kind, &'static str, u64)> {
    let mut rng = Random(20261003);
    let special: [f64; 31] = [
        0.0,
        -0.0,
        1.0,
        -1.0,
        0.1,
        0.5,
        2.5,
        1.0 / 3.0,
        2.0 / 3.0,
        1e-7,
        123456789.0,
        1234567890123.0,
        9.999999999,
        99999.99995,
        0.000123456789,
        1e21,
        1e22,
        9007199254740992.0,    // 2**53
        9223372036854775808.0, // 2**63
        5e-324,
        2.2250738585072014e-308,
        f64::MAX,
        std::f64::consts::PI,
        std::f64::consts::E,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        1.5,
        0.05,
        0.15,
        0.25,
    ];
    let mut doubles: Vec<u64> = special.iter().map(|x| x.to_bits()).collect();
    // Every exponent, random mantissas - the whole double range.
    doubles.extend((0..6000).map(|_| rng.bits64()));
    // What a REAL looks like by the time matiec formats it: a float32
    // widened to double - most PLC values pass through here.
    doubles.extend((0..3000).map(|_| (f32::from_bits(rng.bits64() as u32) as f64).to_bits()));
    // Ordinary magnitudes, where rounding at the 10th digit matters most.
    doubles.extend((0..3000).map(|_| rng.uniform(-1e6, 1e6).to_bits()));
    doubles.extend((0..2000).map(|_| {
        let x = rng.uniform(0.0, 100.0);
        let digits = rng.randint(0, 6) as usize;
        round_to(x, digits).to_bits()
    }));

    let mut cases = Vec::new();
    for fmt in ["%.10g", "%g", "%09.6f", "%.17g", "%e", "%.3f"] {
        cases.extend(doubles.iter().map(|&b| (Kind::F64, fmt, b)));
    }
    let mut ints64: Vec<u64> = vec![0, 1, (1 << 63) - 1, 1 << 63, u64::MAX];
    ints64.extend((0..3000).map(|_| rng.bits64()));
    for fmt in ["%lld", "%llu", "16#%llx"] {
        cases.extend(ints64.iter().map(|&v| (Kind::I64, fmt, v)));
    }
    let mut ints32: Vec<i64> = vec![0, 5, -5, 59, 99, (1 << 31) - 1];
    ints32.extend((0..2000).map(|_| rng.randint(-(1 << 31), (1 << 31) - 1)));
    for fmt in ["%d", "%2.2d", "T#%dd"] {
        cases.extend(
            ints32
                .iter()
                .map(|&v| (Kind::I32, fmt, (v as u64) & 0xFFFF_FFFF)),
        );
    }
    cases
}

/// The harness, libm and printf built to one module, with the per-file
/// flags the build's st command gives these files (the `printf_wasm`
/// fixture).
fn printf_wasm(dir: &Path) -> PathBuf {
    let modkit = toolchain_dir().parent().unwrap().join("modkit");
    let harness = dir.join("harness.c");
    std::fs::write(&harness, harness_c()).unwrap();
    let (libm_dir, printf_dir) = (modkit.join("libm"), modkit.join("printf"));
    let c_files = |d: &Path| {
        let mut found: Vec<PathBuf> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|x| x == "c"))
            .collect();
        found.sort();
        found
    };
    let libm = c_files(&libm_dir);
    let printf = c_files(&printf_dir);
    let mut private_flags: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for src in &libm {
        private_flags.insert(
            src.clone(),
            vec!["-I".into(), libm_dir.display().to_string()],
        );
    }
    for src in &printf {
        private_flags.insert(
            src.clone(),
            vec![
                "-I".into(),
                printf_dir.display().to_string(),
                "-I".into(),
                libm_dir.display().to_string(),
                "-Wno-shift-op-parentheses".into(),
            ],
        );
    }
    let mut sources = vec![harness];
    sources.extend(libm);
    sources.extend(printf);
    let out = dir.join("printf.wasm");
    let options = CompileOptions {
        private_flags,
        ..CompileOptions::default()
    };
    if let Err(exit) = compile_wasm(&sources, &[], &out, &options) {
        panic!("compile_wasm: {:?}", exit.message);
    }
    out
}

#[test]
fn test_vsnprintf_agrees_with_the_c_library() {
    let Some(node) = node_executable() else {
        eprintln!("skipped: node not found");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let wasm = printf_wasm(tmp.path());
    let cases = cases();
    let cases_path = tmp.path().join("cases.json");
    // As strings: a 64-bit bit pattern does not survive a JSON number
    // (JavaScript reads it as a double, 53 bits exact).
    let as_json: Vec<Value> = cases
        .iter()
        .map(|(kind, fmt, value)| json!([kind.name(), fmt, value.to_string()]))
        .collect();
    std::fs::write(&cases_path, serde_json::to_vec(&as_json).unwrap()).unwrap();
    let runner = tmp.path().join("run.js");
    std::fs::write(&runner, RUNNER_JS).unwrap();
    let result = Command::new(node)
        .arg(&runner)
        .arg(&wasm)
        .arg(&cases_path)
        .output()
        .expect("node runs");
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let got: Vec<(i64, String)> = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(got.len(), cases.len());

    let mismatches: Vec<String> = cases
        .iter()
        .zip(&got)
        .filter_map(|(&(kind, fmt, value), ours)| {
            let want = reference(kind, fmt, value);
            (*ours != want)
                .then(|| format!("({fmt:?}, {:?}, {value}, {ours:?}, {want:?})", kind.name()))
        })
        .collect();
    assert!(
        mismatches.is_empty(),
        "{} of {} differ from the C library; first ones:\n{}",
        mismatches.len(),
        cases.len(),
        mismatches[..mismatches.len().min(10)].join("\n")
    );
    assert!(cases.len() > 90000);
}
