//! THE SAME SOURCE GIVES THE SAME BYTES: a program built twice with one
//! SOURCE_DATE_EPOCH, on what would be two machines - another folder,
//! another home, cache and temporary folder, two compiles at a time against
//! eight - is one file, and so is the `.aot` wamrc makes of it for each
//! controller. It is what lets anybody check a program by building it
//! again, and a signature on one mean what was signed.
//!
//! Held on whole files: reused_objects.rs blanks the build time and asks
//! about the kept objects; here nothing is blanked.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use support::{build_binary, installed_compiler, mpy_environment, said, toolchain_dir};
use wasmplc_toolchain::build::wamrc_bin;

/// 2026-01-01T00:00:00Z.
const EPOCH: &str = "1767225600";

/// What differs between two machines, and must not show.
struct Machine {
    root: PathBuf,
    jobs: &'static str,
}

impl Machine {
    fn new(root: PathBuf, jobs: &'static str) -> Machine {
        for folder in ["src", "home", "cache", "tmp"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        for entry in std::fs::read_dir(toolchain_dir().join("examples")).unwrap() {
            let from = entry.unwrap().path();
            if from.is_file() {
                std::fs::copy(&from, root.join("src").join(from.file_name().unwrap())).unwrap();
            }
        }
        Machine { root, jobs }
    }

    fn source(&self, name: &str) -> String {
        self.root.join("src").join(name).to_str().unwrap().into()
    }

    /// wasmplc-build with `args`, and the file it wrote.
    fn run(&self, args: &[String], environment: &[(String, String)], out: &str) -> Vec<u8> {
        let out = self.root.join(out);
        let result = Command::new(build_binary())
            .args(args)
            .arg("-o")
            .arg(&out)
            .current_dir(&self.root)
            .envs(environment.iter().map(|(k, v)| (k, v)))
            .env("HOME", self.root.join("home"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("TMPDIR", self.root.join("tmp"))
            .env("WASMPLC_COMPILE_JOBS", self.jobs)
            .env("SOURCE_DATE_EPOCH", EPOCH)
            .env_remove("WASMPLC_SHARED_OBJECTS_DIR")
            .output()
            .expect("wasmplc-build runs");
        assert!(result.status.success(), "{args:?}: {}", said(&result));
        std::fs::read(out).unwrap()
    }
}

/// Where two files first differ, for a failure somebody can act on: two
/// whole modules printed say nothing.
fn assert_same(a: &[u8], b: &[u8], what: &str) {
    if a != b {
        let at = a
            .iter()
            .zip(b)
            .position(|(x, y)| x != y)
            .unwrap_or(a.len().min(b.len()));
        let near = |d: &[u8]| {
            String::from_utf8_lossy(&d[at.saturating_sub(40)..d.len().min(at + 40)]).into_owned()
        };
        panic!(
            "{what}: two builds differ ({} and {} bytes), first at byte {at}:\n  {:?}\n  {:?}",
            a.len(),
            b.len(),
            near(a),
            near(b)
        );
    }
}

fn two_machines(root: &Path) -> (Machine, Machine) {
    (
        Machine::new(root.join("one"), "2"),
        Machine::new(root.join("another/in/a/deeper/folder"), "8"),
    )
}

/// The `st` command of `stem` with `more`, on iecf.
fn st(machine: &Machine, iecf: &[String], stem: &str, more: &[String]) -> Vec<String> {
    let mut args = vec!["st".to_owned(), machine.source(&format!("{stem}.st"))];
    args.extend(iecf.iter().cloned());
    args.extend(["--version".into(), "1.0.0".into()]);
    args.extend(more.iter().cloned());
    args
}

/// Builds `stem` on both machines; then its `.aot` for every controller,
/// where this wamrc is there.
fn hold(stem: &str, inputs: &[(&str, &str)], debug: bool, environment: &[(String, String)]) {
    let iecf = match installed_compiler("iecf") {
        Ok(iecf) => iecf.flags.clone(),
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let (one, another) = two_machines(tmp.path());
    let build = |machine: &Machine| {
        let mut more: Vec<String> = Vec::new();
        for (flag, file) in inputs {
            more.extend([(*flag).to_owned(), machine.source(file)]);
        }
        if debug {
            more.push("--debug".into());
        }
        machine.run(
            &st(machine, &iecf, stem, &more),
            environment,
            "program.wasm",
        )
    };
    let module = build(&one);
    assert_same(&module, &build(&another), stem);
    assert!(
        module
            .windows(25)
            .any(|w| w == b"2026-01-01T00:00:00+00:00"),
        "{stem}: `built` is SOURCE_DATE_EPOCH's time"
    );
    // A debug build is never compiled ahead of time.
    if debug {
        return;
    }
    if wamrc_bin().is_none() {
        eprintln!("the .aot half skipped: no wamrc");
        return;
    }
    for target in ["esp32s3", "rp2040", "stm32f7_fpu"] {
        let aot = |machine: &Machine| {
            let args = ["aot", "program.wasm", "--aot-target", target].map(String::from);
            machine.run(&args, &[], &format!("{target}.aot"))
        };
        assert_same(&aot(&one), &aot(&another), &format!("{stem} for {target}"));
    }
}

#[test]
fn test_an_st_program_is_the_same_file_wherever_it_is_built() {
    hold("demo_sfc", &[], false, &[]);
}

#[test]
fn test_a_program_with_io_is_the_same_file_wherever_it_is_built() {
    hold("demo_io", &[("--io-map", "demo_io_map.json")], false, &[]);
}

#[test]
fn test_a_debug_build_is_the_same_file_wherever_it_is_built() {
    hold("demo_multitask", &[], true, &[]);
}

#[test]
fn test_a_python_program_is_the_same_file_wherever_it_is_built() {
    let mpy = match mpy_environment() {
        Ok(mpy) => mpy,
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let inputs = [
        ("--config", "demo_py.wasmplc.json"),
        ("--py", "demo_py_super.py"),
    ];
    hold("demo_py", &inputs, false, &mpy);
}

#[test]
fn test_a_source_date_epoch_that_is_no_time_stops_the_build() {
    let iecf = match installed_compiler("iecf") {
        Ok(iecf) => iecf.flags.clone(),
        Err(why) => {
            eprintln!("skipped: {why}");
            return;
        }
    };
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("program.wasm");
    let result = Command::new(build_binary())
        .arg("st")
        .arg(toolchain_dir().join("examples/demo_math.st"))
        .args(&iecf)
        .arg("-o")
        .arg(&out)
        .env("SOURCE_DATE_EPOCH", "yesterday")
        .output()
        .expect("wasmplc-build runs");
    assert!(!result.status.success() && !out.exists());
    assert!(
        said(&result).contains("SOURCE_DATE_EPOCH"),
        "{}",
        said(&result)
    );
}
