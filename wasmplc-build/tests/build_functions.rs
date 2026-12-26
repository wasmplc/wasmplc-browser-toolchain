//! The Python tests that imported build.py's functions, ported: what
//! plctest and the server take from the build besides its command line.
//!
//! - test_aot_targets.py: cross-compiling an artifact for a controller.
//!   wamrc itself is not run: targeting Xtensa needs LLVM with an
//!   experimental backend from Espressif's fork, which is not something a
//!   test suite can build. A stand-in records the command line instead,
//!   which is exactly the part that has to be right.
//! - test_aot_sections.py: the real wamrc keeps the custom sections;
//!   where the Python skipped, a missing wamrc fails and says what to install.
//! - test_reused_objects.py's `compile_jobs` tests.
//! - test_matiec_env.py.
//!
//! The environment is the process's: the tests that set it hold one lock.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::json;
use wasmplc_modkit::wasm_sections::custom_section;
use wasmplc_toolchain::build::{
    aot_compile, aot_target, aot_target_for_module, aot_text_size, cache_fit_note, compile_jobs,
    matiec_env, maybe_aot, stamp_aot_arm_floats, wamrc_bin, wasm_float_ops, ArmFloats, AOT_TARGETS,
    AOT_TARGET_NAMES_SORTED, WASMPLC_CUSTOM_SECTIONS,
};

static ENVIRONMENT: Mutex<()> = Mutex::new(());

fn environment() -> std::sync::MutexGuard<'static, ()> {
    ENVIRONMENT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The head of an .aot as wamrc writes it for a Cortex-M - magic, version,
/// the target-info section, e_machine ARM, e_flags EABI 5 and NO float-ABI
/// bit, whichever ABI was asked for.
fn arm_aot_head() -> Vec<u8> {
    let mut head = b"\0aot".to_vec();
    head.extend(5u32.to_le_bytes());
    head.extend(0u32.to_le_bytes());
    head.extend(48u32.to_le_bytes());
    for half in [0u16, 0, 1, 40] {
        head.extend(half.to_le_bytes());
    }
    head.extend(1u32.to_le_bytes());
    head.extend(0x0500_0000u32.to_le_bytes());
    head.extend(2u64.to_le_bytes());
    head.extend(0u64.to_le_bytes());
    let mut name = b"thumbv7em".to_vec();
    name.resize(16, 0);
    head.extend(name);
    head
}

/// The argument that makes a script written by [`executable`] exit at once.
const PROBE: &str = "--wasmplc-test-probe";

/// Writes a shell script and makes it executable - and runnable, which is
/// not the same while the tests run in parallel. A test in another thread
/// that starts a program in the moment this one holds the file open for
/// writing gives its child a copy of that descriptor, until the child's
/// own exec closes it; meanwhile Linux refuses to run the file (ETXTBSY,
/// "Text file busy"), and a test failed so about one run in three. So the
/// script is run once here, with [`PROBE`], until it runs: from then on no
/// one holds it for writing, and nobody writes it again.
fn executable(path: &Path, text: &str) {
    let body = text.strip_prefix("#!/bin/sh\n").expect("a /bin/sh script");
    let text = format!("#!/bin/sh\n[ \"$1\" = \"{PROBE}\" ] && exit 0\n{body}");
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    const ETXTBSY: i32 = 26; // Linux
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match std::process::Command::new(path).arg(PROBE).status() {
            Ok(status) => {
                assert!(status.success(), "{} {PROBE}: {status}", path.display());
                return;
            }
            Err(e) if e.raw_os_error() == Some(ETXTBSY) && std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(e) => panic!("{} does not run: {e}", path.display()),
        }
    }
}

/// A wamrc that writes its argv where the test can read it, and writes
/// `payload` where it was asked to write its output.
struct FakeWamrc {
    script: PathBuf,
    log: PathBuf,
}

impl FakeWamrc {
    fn new(dir: &Path, payload: &[u8], append: bool) -> Self {
        let log = dir.join("argv.txt");
        let script = dir.join("wamrc");
        let payload_path = dir.join("fake.aot");
        std::fs::write(&payload_path, payload).unwrap();
        executable(
            &script,
            &format!(
                "#!/bin/sh\nprintf \"%s\\n\" \"$@\" {} {}\n\
                 while [ $# -gt 0 ]; do if [ \"$1\" = \"-o\" ]; then shift; cp {} \"$1\"; fi; shift; done\n",
                if append { ">>" } else { ">" },
                log.display(),
                payload_path.display()
            ),
        );
        FakeWamrc { script, log }
    }

    fn arm(dir: &Path) -> Self {
        FakeWamrc::new(dir, &arm_aot_head(), false)
    }

    /// A wamrc whose output carries a text section of a chosen size.
    fn emitting(dir: &Path, text_size: u32) -> Self {
        let mut payload = b"\0aot".to_vec();
        payload.extend(5u32.to_le_bytes());
        payload.extend(2u32.to_le_bytes());
        payload.extend(text_size.to_le_bytes());
        payload.resize(payload.len() + text_size as usize, 0);
        FakeWamrc::new(dir, &payload, true)
    }

    fn wamrc(&self) -> Option<&str> {
        self.script.to_str()
    }

    fn argv(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn empty_module(dir: &Path) -> PathBuf {
    let wasm = dir.join("p.wasm");
    std::fs::write(&wasm, b"\0asm\x01\0\0\0").unwrap();
    wasm
}

#[test]
fn test_the_host_target_is_what_aot_always_meant() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let wasm = empty_module(tmp.path());
    assert!(aot_compile(
        &wasm,
        &tmp.path().join("p.aot"),
        "host",
        false,
        fake.wamrc()
    )
    .unwrap());
    let argv = fake.argv();
    assert!(
        !argv.contains(&"--target=xtensa".into()),
        "the host build must not cross-compile"
    );
    assert!(!argv.contains(&"--xip".into()));
}

#[test]
fn test_esp32s3_cross_compiles_for_the_right_part() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let wasm = empty_module(tmp.path());
    assert!(aot_compile(
        &wasm,
        &tmp.path().join("p.aot"),
        "esp32s3",
        false,
        fake.wamrc()
    )
    .unwrap());
    let argv = fake.argv();
    assert!(argv.contains(&"--target=xtensa".into()));
    assert!(argv.contains(&"--cpu=esp32s3".into()));
}

/// XIP is the point on this target: the code stays in the flash slot, so
/// the controller needs no executable-RAM arena and has no program-size
/// ceiling. --size-level=0 and the named intrinsics are what make it work
/// (spec/aot-xtensa.md).
#[test]
fn test_esp32s3_runs_from_flash() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let wasm = empty_module(tmp.path());
    assert!(aot_compile(
        &wasm,
        &tmp.path().join("p.aot"),
        "esp32s3",
        false,
        fake.wamrc()
    )
    .unwrap());
    let argv = fake.argv();
    assert!(argv.contains(&"--xip".into()));
    assert!(argv.contains(&"--size-level=0".into()));
    let intrinsics = argv
        .iter()
        .find(|a| a.starts_with("--enable-builtin-intrinsics="))
        .expect("the intrinsics are named");
    for name in [
        "f64xi32",
        "f64xi64",
        "f32xi64",
        "f64_promote_f32",
        "f32_demote_f64",
        "llvm.experimental.constrained.fdiv.f32",
        "i64.div_s",
        "i64.div_u",
        "i64.rem_s",
        "i64.rem_u",
        "llvm.sqrt.f32",
    ] {
        assert!(intrinsics.contains(name), "{name}");
    }
    // ...and nothing that sends float add/multiply through WAMR (20x), nor
    // 64-bit multiply, shift, AND and OR, which the S3 does inline.
    assert!(!intrinsics.contains("f32.common") && !intrinsics.contains("fp.common"));
    assert!(!intrinsics.contains("i64.common"));
}

/// wamrc drops every custom section unless each is named, and without
/// them an artifact has no identity, no symbols and no I/O manifest -
/// silently. No target may quietly stop paying attention to it.
#[test]
fn test_every_target_keeps_the_custom_sections() {
    for target in AOT_TARGET_NAMES_SORTED {
        let tmp = tempfile::tempdir().unwrap();
        let fake = FakeWamrc::arm(tmp.path());
        let wasm = empty_module(tmp.path());
        aot_compile(
            &wasm,
            &tmp.path().join("p.aot"),
            target,
            false,
            fake.wamrc(),
        )
        .unwrap();
        let argv = fake.argv();
        let emitted = argv
            .iter()
            .find(|a| a.starts_with("--emit-custom-sections="))
            .unwrap_or_else(|| panic!("{target} would ship an artifact with no identity"));
        let mut named: Vec<&str> = emitted.split_once('=').unwrap().1.split(',').collect();
        named.sort();
        let mut wanted = WASMPLC_CUSTOM_SECTIONS.to_vec();
        wanted.sort();
        assert_eq!(named, wanted);
    }
}

fn e_flags(aot: &Path) -> u32 {
    let bytes = std::fs::read(aot).unwrap();
    u32::from_le_bytes(bytes[28..32].try_into().unwrap())
}

/// WAMR writes the same header for every Cortex-M artifact; the marks are
/// the only thing a firmware has to refuse by (wasmplc-core/src/wasmplc_slot.h).
#[test]
fn test_an_arm_artifact_is_marked_with_what_it_does_with_floats() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let wasm = empty_module(tmp.path());
    for (target, flags) in [
        ("stm32f7_fpu", 0x0501_0000u32),
        ("stm32f7_vfp", 0x0501_0400),
        // No FPU: nothing to mark.
        ("rp2040", 0x0500_0000),
    ] {
        let aot = tmp.path().join(format!("{target}.aot"));
        aot_compile(&wasm, &aot, target, false, fake.wamrc()).unwrap();
        assert_eq!(e_flags(&aot), flags, "{target}");
    }
    // The names a firmware answers with, each its own (single_image.cmake).
    // None for a firmware without the FPU: its code would be patched.
    assert!(aot_target("stm32f7").is_none());
    assert_eq!(
        aot_target("stm32f7_fpu").unwrap().arch,
        Some("thumbv7em_softfp_sp")
    );
    assert_eq!(
        aot_target("stm32f7_vfp").unwrap().arch,
        Some("thumbv7em_vfp")
    );
    assert_eq!(aot_target("rp2040").unwrap().arch, Some("thumbv6m"));
}

/// The Cortex-M0+ has no divide, no FPU and no CLZ: each is a libgcc call
/// in LLVM's code - a relocation into the text, which the Pico refuses -
/// unless WAMR's own table does it. The bit counts are named by their LLVM
/// names: WAMR matches single items by those (`i32.clz` does nothing).
#[test]
fn test_the_rp2040_target_leaves_nothing_to_libgcc() {
    let args = aot_target("rp2040").unwrap().args;
    assert!(args.contains(&"--target=thumbv6m"));
    assert!(args.contains(&"--xip"));
    let intrinsics = args
        .iter()
        .find(|a| a.starts_with("--enable-builtin-intrinsics="))
        .expect("named intrinsics");
    for name in [
        "i32.common",
        "i64.common",
        "fp.common",
        "fpxint",
        "f64_promote_f32",
        "f32_demote_f64",
        "llvm.ctlz.i32",
        "llvm.ctlz.i64",
        "llvm.cttz.i32",
        "llvm.cttz.i64",
    ] {
        assert!(intrinsics.split([',', '=']).any(|n| n.trim() == name), "{name}");
    }
}

/// The STM32F746's FPU is single precision: a 64-bit FPU instruction is an
/// undefined one there, so both FPU targets take that half away.
#[test]
fn test_the_fpu_targets_never_emit_double_precision() {
    for target in ["stm32f7_fpu", "stm32f7_vfp"] {
        let features = aot_target(target)
            .unwrap()
            .args
            .iter()
            .find(|a| a.starts_with("--cpu-features="))
            .expect("named features");
        assert!(
            features.contains("-fp64") && features.contains("+fp-armv8d16sp"),
            "{target}"
        );
    }
    assert!(aot_target("stm32f7_fpu")
        .unwrap()
        .args
        .contains(&"--target-abi=eabi"));
    assert!(aot_target("stm32f7_vfp")
        .unwrap()
        .args
        .contains(&"--target-abi=eabihf"));
}

/// A wrong mark is worse than none: if wamrc produced something else than
/// the table expected, the build stops.
#[test]
fn test_the_mark_is_refused_on_what_is_not_an_arm_aot() {
    let tmp = tempfile::tempdir().unwrap();
    let other = tmp.path().join("x.aot");
    let mut head = arm_aot_head();
    head[22..24].copy_from_slice(&94u16.to_le_bytes()); // EM_XTENSA
    std::fs::write(&other, head).unwrap();
    let refused = stamp_aot_arm_floats(
        &other,
        ArmFloats {
            hard_abi: false,
            uses_fpu: true,
        },
    )
    .unwrap_err();
    assert_eq!(refused.code, 1);
    assert!(refused
        .message
        .unwrap()
        .ends_with("is not an ARM .aot - its floats cannot be marked"));
}

#[test]
fn test_an_unknown_target_is_refused_by_name() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let wasm = empty_module(tmp.path());
    let refused = aot_compile(
        &wasm,
        &tmp.path().join("p.aot"),
        "esp32s2",
        false,
        fake.wamrc(),
    )
    .unwrap_err();
    assert!(
        refused.message.unwrap().contains("esp32s3"),
        "the refusal should list what IS known"
    );
}

/// Declared-absent, matiec's pattern: a device without the toolchain
/// reports that it cannot, rather than failing a build confusingly.
#[test]
fn test_a_missing_wamrc_is_absence_not_failure() {
    let _env = environment();
    let tmp = tempfile::tempdir().unwrap();
    std::env::set_var("WASMPLC_WAMRC_BIN", tmp.path().join("nope"));
    assert_eq!(wamrc_bin(), None);
    let wasm = empty_module(tmp.path());
    assert!(!aot_compile(&wasm, &tmp.path().join("p.aot"), "esp32s3", false, None).unwrap());
    std::env::remove_var("WASMPLC_WAMRC_BIN");
}

/// Same precedence as WASMPLC_MATIEC_BIN: the installer's choice wins over
/// whatever happens to be installed.
#[test]
fn test_an_explicit_binary_beats_the_path() {
    let _env = environment();
    let tmp = tempfile::tempdir().unwrap();
    let chosen = tmp.path().join("wamrc-xtensa");
    executable(&chosen, "#!/bin/sh\n");
    let path_before = std::env::var_os("PATH");
    std::env::set_var("WASMPLC_WAMRC_BIN", &chosen);
    std::env::set_var("PATH", tmp.path());
    assert_eq!(wamrc_bin(), Some(chosen.display().to_string()));
    std::env::remove_var("WASMPLC_WAMRC_BIN");
    if let Some(path) = path_before {
        std::env::set_var("PATH", path);
    }
}

/// A target that exists in the table but not on the command line would be
/// unreachable; one on the command line but not in the table would fail
/// late.
#[test]
fn test_the_cli_offers_the_targets_it_supports() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_wasmplc-build"))
        .args(["st", "--help"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    for target in AOT_TARGETS {
        assert!(
            text.contains(target.name),
            "--aot-target does not offer {}",
            target.name
        );
    }
}

/// It is the CODE that has to fit a cache or an arena, and that is not the
/// file size - an .aot also carries data, tables and WasmPLC's custom
/// sections.
#[test]
fn test_aot_text_size_reads_the_code_section() {
    let tmp = tempfile::tempdir().unwrap();
    let f = tmp.path().join("p.aot");
    let mut aot = b"\0aot".to_vec();
    aot.extend(5u32.to_le_bytes());
    aot.extend(2u32.to_le_bytes());
    aot.extend(1234u32.to_le_bytes());
    aot.resize(aot.len() + 1234, 0);
    std::fs::write(&f, aot).unwrap();
    assert_eq!(aot_text_size(&f).unwrap(), 1234);
    std::fs::write(&f, b"not an aot at all").unwrap();
    assert_eq!(
        aot_text_size(&f).unwrap(),
        0,
        "a non-AOT must not be read as code"
    );
}

/// ONE artifact shape: a controller runs its program execute-in-place; it is
/// never rebuilt to be copied into RAM, however big the code is.
#[test]
fn test_every_program_runs_from_flash() {
    for code_size in [8 * 1024, 40 * 1024, 200 * 1024] {
        let tmp = tempfile::tempdir().unwrap();
        let fake = FakeWamrc::emitting(tmp.path(), code_size);
        let wasm = empty_module(tmp.path());
        assert!(aot_compile(
            &wasm,
            &tmp.path().join("p.aot"),
            "esp32s3",
            true,
            fake.wamrc()
        )
        .unwrap());
        let argv = fake.argv();
        assert_eq!(
            argv.iter().filter(|a| *a == "-o").count(),
            1,
            "{code_size} bytes should compile exactly once"
        );
        assert_eq!(
            argv.iter().filter(|a| *a == "--xip").count(),
            1,
            "and that one artifact runs from flash"
        );
    }
}

fn tasks_wasm(dir: &Path) -> PathBuf {
    let wasm = dir.join("p.wasm");
    let tasks = json!([{"name": "task0", "interval_us": 10000, "divisor": 1}]);
    let mut bytes = b"\0asm\x01\0\0\0".to_vec();
    bytes.extend(custom_section(
        "wasmplc.tasks",
        tasks.to_string().as_bytes(),
    ));
    std::fs::write(&wasm, bytes).unwrap();
    wasm
}

/// The good case is worth saying out loud: it is the one where this
/// platform gives everything it has. (The Python read the line off
/// stdout; here the note aot_compile prints is checked as it makes it.)
#[test]
fn test_a_program_that_fits_the_cache_is_told_so() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::emitting(tmp.path(), 8 * 1024);
    let wasm = tasks_wasm(tmp.path());
    let aot = tmp.path().join("p.aot");
    assert!(aot_compile(&wasm, &aot, "esp32s3", false, fake.wamrc()).unwrap());
    let icache = aot_target("esp32s3").unwrap().icache_bytes.unwrap();
    let said = cache_fit_note(aot_text_size(&aot).unwrap(), icache).unwrap();
    assert!(said.contains("fits") && said.contains("full speed"));
    assert!(said.contains("8192"));
}

/// Deliberately silent: past the cache each scan costs more, but the build
/// knows neither the cycle nor the scan, so it has nothing to add.
#[test]
fn test_a_program_bigger_than_the_cache_says_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::emitting(tmp.path(), 40 * 1024);
    let wasm = tasks_wasm(tmp.path());
    let aot = tmp.path().join("p.aot");
    assert!(aot_compile(&wasm, &aot, "esp32s3", false, fake.wamrc()).unwrap());
    let icache = aot_target("esp32s3").unwrap().icache_bytes.unwrap();
    assert_eq!(cache_fit_note(aot_text_size(&aot).unwrap(), icache), None);
}

/// `wasmplc-build st x.st -o x.aot --aot` wrote the module to x.aot and then
/// asked wamrc to compile x.aot into x.aot - exit 255, no word of why
/// (2026-12-05). The module moves to x.wasm and x.aot is compiled from it.
#[test]
fn test_an_aot_output_name_is_not_also_the_input() {
    let _env = environment();
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    std::env::set_var("WASMPLC_WAMRC_BIN", &fake.script);
    let out = tmp.path().join("x.aot");
    std::fs::write(&out, b"\0asm\x01\0\0\0").unwrap();
    maybe_aot(true, Some("esp32s3"), &out).unwrap();
    std::env::remove_var("WASMPLC_WAMRC_BIN");
    let argv = fake.argv();
    let real = |p: &Path| std::fs::canonicalize(p).unwrap().display().to_string();
    assert_eq!(argv.last().unwrap(), &real(&tmp.path().join("x.wasm")));
    let o = argv.iter().position(|a| a == "-o").unwrap();
    assert_eq!(argv[o + 1], real(&out));
    assert_eq!(
        std::fs::read(tmp.path().join("x.wasm")).unwrap(),
        b"\0asm\x01\0\0\0"
    );
}

#[test]
fn test_a_wasm_output_name_still_gets_its_aot_beside_it() {
    let _env = environment();
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    std::env::set_var("WASMPLC_WAMRC_BIN", &fake.script);
    let out = tmp.path().join("x.wasm");
    std::fs::write(&out, b"\0asm\x01\0\0\0").unwrap();
    maybe_aot(true, Some("host"), &out).unwrap();
    std::env::remove_var("WASMPLC_WAMRC_BIN");
    let argv = fake.argv();
    let real = |p: &Path| std::fs::canonicalize(p).unwrap().display().to_string();
    assert_eq!(argv.last().unwrap(), &real(&out));
    let o = argv.iter().position(|a| a == "-o").unwrap();
    assert_eq!(argv[o + 1], real(&tmp.path().join("x.aot")));
}

#[test]
fn test_aot_compile_refuses_one_file_for_both() {
    let tmp = tempfile::tempdir().unwrap();
    let fake = FakeWamrc::arm(tmp.path());
    let same = tmp.path().join("x.aot");
    std::fs::write(&same, b"\0asm\x01\0\0\0").unwrap();
    let refused = aot_compile(&same, &same, "host", false, fake.wamrc()).unwrap_err();
    assert!(refused
        .message
        .unwrap()
        .contains("both the module and the AOT output"));
    assert!(!fake.log.exists(), "wamrc must not be run");
}

// -- soft code for a program whose floats are all LREAL (single-precision FPU) --

/// A wasm module holding only a code section: each body's instructions,
/// with no locals. Enough for wasm_float_ops, which reads nothing else.
fn module(bodies: &[&[u8]]) -> Vec<u8> {
    let mut code = vec![bodies.len() as u8];
    for b in bodies {
        code.push(b.len() as u8 + 1);
        code.push(0);
        code.extend_from_slice(b);
    }
    let mut out = b"\0asm\x01\0\0\0".to_vec();
    out.push(10);
    out.push(code.len() as u8);
    out.extend(code);
    out
}

const F32_ADD: u8 = 0x92;
const F64_ADD: u8 = 0xa0;
const F64_LT: u8 = 0x63;
const I32_ADD: u8 = 0x6a;
const END: u8 = 0x0b;

#[test]
fn test_float_instructions_are_counted_by_precision() {
    assert_eq!(
        wasm_float_ops(&module(&[
            &[F32_ADD, F32_ADD, END],
            &[F64_ADD, F64_LT, I32_ADD, END]
        ])),
        Ok((2, 2))
    );
    assert_eq!(wasm_float_ops(&module(&[&[I32_ADD, END]])), Ok((0, 0)));
}

/// Immediates are stepped over: an f64.const whose eight bytes are all
/// 0x92, an i32.const of 0x92 0x01, a load's two fields.
#[test]
fn test_a_constant_that_looks_like_an_instruction_is_not_counted() {
    let mut body = vec![0x44];
    body.extend([0x92; 8]);
    body.extend([0x41, 0x92, 0x01, 0x28, 0x92, 0x01, 0xa0, 0x01, END]);
    assert_eq!(wasm_float_ops(&module(&[&body])), Ok((0, 0)));
}

#[test]
fn test_a_module_it_cannot_walk_is_said_so() {
    assert!(wasm_float_ops(&module(&[&[0xfd, 0x0c, END]])).is_err()); // SIMD
    let cut = module(&[&[F64_ADD, END]]);
    assert!(wasm_float_ops(&cut[..cut.len() - 3]).is_err()); // cut short
    assert!(wasm_float_ops(b"not wasm").is_err());
}

/// Every program for the STM32F7's FPU target keeps it, LREAL-only ones
/// included (2026-12-20): the soft code it once gave those is patched at
/// load, and the FPU target is not.
#[test]
fn test_every_program_for_the_fpu_target_keeps_it() {
    let cases: [&[&[u8]]; 4] = [
        &[&[F64_ADD, END]],
        &[&[F64_ADD, END], &[F32_ADD, END]],
        &[&[F32_ADD, END]],
        &[&[I32_ADD, END]],
    ];
    for bodies in cases {
        assert_eq!(
            aot_target_for_module("stm32f7_fpu", &module(bodies)),
            "stm32f7_fpu"
        );
    }
}

#[test]
fn test_other_targets_and_unreadable_modules_keep_their_target() {
    let lreal = module(&[&[F64_ADD, END]]);
    for target in ["esp32s3", "stm32f7_vfp", "host"] {
        assert_eq!(aot_target_for_module(target, &lreal), target);
    }
    assert_eq!(
        aot_target_for_module("stm32f7_fpu", b"not wasm"),
        "stm32f7_fpu"
    );
}

/// A target whose code runs in place never sends a program code that must
/// be patched: one it names for some programs runs in place too.
#[test]
fn test_a_target_that_runs_in_place_names_only_one_that_does() {
    for target in AOT_TARGETS.iter().filter(|t| t.args.contains(&"--xip")) {
        if let Some(other) = target.doubles_only {
            assert!(
                aot_target(other).unwrap().args.contains(&"--xip"),
                "{} names {other}, whose code is patched at load",
                target.name
            );
        }
    }
}

// ---- test_aot_sections.py: the real wamrc ----

/// A real wasm module carrying one of each wasmplc section, built with the
/// zig every module is built with.
fn module_with_sections(dir: &Path) -> PathBuf {
    let source = dir.join("base.c");
    let base = dir.join("base.wasm");
    std::fs::write(
        &source,
        "int counter;\n__attribute__((export_name(\"scan\"))) void scan(void) { counter += 1; }\n",
    )
    .unwrap();
    let compiler =
        wasmplc_modkit::wasm_cc::zig_cc("wasm32-freestanding").expect("zig, as the build needs it");
    let status = std::process::Command::new(&compiler[0])
        .args(&compiler[1..])
        .args(["-O2", "-nostdlib", "-Wl,--no-entry", "-o"])
        .arg(&base)
        .arg(&source)
        .status()
        .unwrap();
    assert!(status.success());
    let mut blob = std::fs::read(&base).unwrap();
    for name in WASMPLC_CUSTOM_SECTIONS {
        blob.extend(custom_section(name, b"{}"));
    }
    let out = dir.join("with_sections.wasm");
    std::fs::write(&out, blob).unwrap();
    out
}

fn sections_in(blob: &[u8]) -> Vec<&'static str> {
    WASMPLC_CUSTOM_SECTIONS
        .into_iter()
        .filter(|n| blob.windows(n.len()).any(|w| w == n.as_bytes()))
        .collect()
}

fn wamrc_on_path() -> Option<PathBuf> {
    wasmplc_toolchain::build::which("wamrc")
}

#[test]
fn test_aot_keeps_every_wasmplc_section() {
    let Some(wamrc) = wamrc_on_path() else {
        panic!("wamrc is not on PATH - install WAMR's wamrc (wamr-compiler) to run this test");
    };
    let tmp = tempfile::tempdir().unwrap();
    let wasm = module_with_sections(tmp.path());
    assert_eq!(
        sections_in(&std::fs::read(&wasm).unwrap()),
        WASMPLC_CUSTOM_SECTIONS
    );
    let aot = tmp.path().join("out.aot");
    assert!(aot_compile(&wasm, &aot, "host", false, wamrc.to_str()).unwrap());
    assert_eq!(
        sections_in(&std::fs::read(&aot).unwrap()),
        WASMPLC_CUSTOM_SECTIONS,
        "AOT dropped sections: wamrc needs --emit-custom-sections"
    );
}

/// Pins the CAUSE, so the fix cannot be reverted quietly: the same module
/// compiled without the flag loses them.
#[test]
fn test_the_flag_is_actually_what_saves_them() {
    let Some(wamrc) = wamrc_on_path() else {
        panic!("wamrc is not on PATH - install WAMR's wamrc (wamr-compiler) to run this test");
    };
    let tmp = tempfile::tempdir().unwrap();
    let wasm = module_with_sections(tmp.path());
    let bare = tmp.path().join("bare.aot");
    let out = std::process::Command::new(wamrc)
        .arg("-o")
        .arg(&bare)
        .arg(&wasm)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        sections_in(&std::fs::read(&bare).unwrap()).is_empty(),
        "wamrc now keeps custom sections by default"
    );
}

// ---- how many compilers one build runs at once (test_reused_objects.py) ----

/// Not the machine's: a service given two CPUs of sixteen ran sixteen
/// compilers on them. (The Python replaced os.sched_getaffinity; here the
/// calling thread is given two CPUs, which is what sched_getaffinity(0)
/// reads.)
#[test]
fn test_compile_jobs_are_the_cpus_this_process_may_use() {
    let _env = environment();
    std::env::remove_var("WASMPLC_COMPILE_JOBS");
    // SAFETY: plain data, the calling thread's own affinity.
    unsafe {
        let mut before: libc::cpu_set_t = std::mem::zeroed();
        assert_eq!(
            libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut before),
            0
        );
        let allowed: Vec<usize> = (0..libc::CPU_SETSIZE as usize)
            .filter(|&c| libc::CPU_ISSET(c, &before))
            .collect();
        if allowed.len() < 2 {
            eprintln!("one CPU here: compile_jobs is 1 either way");
            assert_eq!(compile_jobs().unwrap(), 1);
            return;
        }
        let mut two: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(allowed[0], &mut two);
        libc::CPU_SET(allowed[1], &mut two);
        assert_eq!(
            libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &two),
            0
        );
        let jobs = compile_jobs().unwrap();
        libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &before);
        assert_eq!(jobs, 2);
    }
}

#[test]
fn test_compile_jobs_can_be_set() {
    let _env = environment();
    std::env::set_var("WASMPLC_COMPILE_JOBS", "1");
    assert_eq!(compile_jobs().unwrap(), 1);
    std::env::set_var("WASMPLC_COMPILE_JOBS", "0");
    assert_eq!(compile_jobs().unwrap(), 1, "never fewer than one");
    std::env::remove_var("WASMPLC_COMPILE_JOBS");
}

#[test]
fn test_compile_jobs_that_are_not_a_number_stop_the_build() {
    let _env = environment();
    std::env::set_var("WASMPLC_COMPILE_JOBS", "many");
    let stopped = compile_jobs().unwrap_err();
    std::env::remove_var("WASMPLC_COMPILE_JOBS");
    assert_eq!(stopped.code, 1);
    assert_eq!(
        stopped.message.unwrap(),
        "wasmplc-build: WASMPLC_COMPILE_JOBS='many' is not a number"
    );
}

// ---- test_matiec_env.py: the one-var matiec env form ----

#[test]
fn test_matiec_env_forms() {
    let _env = environment();
    let saved: Vec<(&str, Option<std::ffi::OsString>)> = [
        "WASMPLC_MATIEC_DIR",
        "WASMPLC_MATIEC_BIN",
        "WASMPLC_MATIEC_LIB",
    ]
    .into_iter()
    .map(|k| (k, std::env::var_os(k)))
    .collect();
    // test_dir_form_derives_both
    std::env::remove_var("WASMPLC_MATIEC_BIN");
    std::env::remove_var("WASMPLC_MATIEC_LIB");
    std::env::set_var("WASMPLC_MATIEC_DIR", "/opt/matiec");
    assert_eq!(
        matiec_env(),
        (
            Some("/opt/matiec/iec2c".into()),
            Some("/opt/matiec/lib".into())
        )
    );
    // test_explicit_pair_wins_over_dir: an explicit half overrides, the
    // other half still derives.
    std::env::set_var("WASMPLC_MATIEC_BIN", "/elsewhere/iec2c");
    assert_eq!(
        matiec_env(),
        (
            Some("/elsewhere/iec2c".into()),
            Some("/opt/matiec/lib".into())
        )
    );
    // test_nothing_set_resolves_nothing
    for (k, _) in &saved {
        std::env::remove_var(k);
    }
    assert_eq!(matiec_env(), (None, None));
    for (k, v) in saved {
        if let Some(v) = v {
            std::env::set_var(k, v);
        }
    }
}
