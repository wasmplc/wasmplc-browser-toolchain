//! AOT: a module compiled by wamrc for one device's CPU, and what is said
//! about it (build.py's `AOT_TARGETS`, `aot_compile` and the functions
//! around them).

use std::path::{Path, PathBuf};

use serde_json::Value;
use wasmplc_modkit::python_text::str_repr;
use wasmplc_modkit::wasm_sections::read_custom_section;

use super::python_behaviour::{print, run_checked, Exit};
use super::wasm_tool;

// wamrc drops every custom section unless it is named. Everything wasmplc
// puts in a module lives in one (wasmplc-core/spec/abi.md §4-5b), so an AOT built
// without this list silently loses ALL of it: no identity (scan engine falls
// back to the filename and version 0.0.0), no symbols (so no live values,
// no watch, no write-by-path), no task metadata, and no `wasmplc.io` - which
// means an AOT-deployed program opens no I/O drivers at all.
//
// Nothing warns. The module loads and runs; it just has no idea what it is
// or what it is wired to. Verified against a real scan engine 2026-08-05.
pub const WASMPLC_CUSTOM_SECTIONS: [&str; 4] = [
    "wasmplc.identity",
    "wasmplc.symbols",
    "wasmplc.tasks",
    "wasmplc.io",
];

/// WAMR's AOT section id for the code (aot_file_format.h).
pub const AOT_SECTION_TYPE_TEXT: u32 = 2;

/// What an ARM target marks in an artifact's e_flags after wamrc
/// ([`stamp_aot_arm_floats`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ArmFloats {
    pub hard_abi: bool,
    pub uses_fpu: bool,
}

/// What each AOT target needs beyond the shared flags. A target is named
/// rather than free-form because the flags are not interchangeable and
/// getting them wrong produces an artifact that fails at LOAD, on the
/// device, with "unknown binary version" or a silent absence of symbols.
///
/// `xip` (execute in place) keeps the code in flash instead of copying it
/// into RAM, which is what makes an ESP32-class part viable at all: an
/// S3 has 512 KB of SRAM. It is shorthand for --enable-indirect-mode
/// --disable-llvm-intrinsics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AotTarget {
    pub name: &'static str,
    pub args: &'static [&'static str],
    pub note: &'static str,
    /// The CPU architecture a device of this target REPORTS as
    /// `capabilities.artifact.arch`. It lives beside the wamrc flags so
    /// the two cannot drift: the entry that knows how to build for a
    /// part is the entry that knows what that part calls itself. None for
    /// `host`, where it is not a build-time fact: [`aot_target_archs`]
    /// fills it in from the running device.
    pub arch: Option<&'static str>,
    /// The controller's instruction cache, used to SAY something about a
    /// program, never to build it differently. Code that fits runs at
    /// RAM speed; code well past it is fetched from flash and costs
    /// more - 1.4x at 40 KB, 15x at 70 KB, measured (spec/aot-xtensa.md
    /// §4). What that means for a device depends entirely on its
    /// period, which is why this is a note and the real check is the
    /// scan time the controller measures.
    pub icache_bytes: Option<u64>,
    /// What wamrc's artifact is marked with (stamp_aot_arm_floats).
    pub floats: Option<ArmFloats>,
    /// The target a program whose float arithmetic is all double precision
    /// is built with instead ([`aot_target_for_module`]).
    pub doubles_only: Option<&'static str>,
}

/// The targets, in build.py's order (`AOT_TARGETS`).
pub const AOT_TARGETS: [AotTarget; 5] = [
    // The engineering server's own architecture - what --aot has always meant here.
    AotTarget {
        name: "host",
        args: &[],
        note: "this device",
        arch: None,
        icache_bytes: None,
        floats: None,
        doubles_only: None,
    },
    // Xtensa LX7. NOTE the toolchain cost: the Xtensa LLVM backend is
    // EXPERIMENTAL and not complete upstream - wamrc must be built against
    // WasmPLC's LLVM (wasmplc-toolchain/wasmplc-build/WAMRC.md, "Why a fork of LLVM"), which is
    // why wamrc is an external here rather than a dependency.
    //
    // --xip, so the controller runs the code straight out of its flash slot: no
    // arena, no SRAM taken from the comm core, and no program-size ceiling
    // (the 64-rung workload runs, and fits in no arena that part can
    // spare). Every flag beside it is load-bearing, and all were measured
    // on the board - spec/aot-xtensa.md:
    //
    // --size-level=0 is what MAKES XIP possible here. The default (3) puts
    //   constants in a separate .literal pool, and every L32R that reads
    //   one becomes a relocation INTO the text - 1,206 for a 16-rung
    //   program - which an artifact that is never patched cannot have. At
    //   0 there are none.
    // --enable-builtin-intrinsics REPLACES the default set, which --xip
    //   would otherwise route through WAMR for every float operation - 20x
    //   slower, measured. Named instead are exactly the operations the
    //   S3 has no instruction for, whose absence leaves a relocation to
    //   libgcc in the text and an artifact the board refuses ("cannot
    //   apply relocation to text section"): double arithmetic, 64-bit
    //   integer division and remainder, every conversion that touches a double or a
    //   64-bit integer (the f64xi32/f64xi64/f32xi64 groups), float <->
    //   double, and float DIVISION (`__divsf3` - the FPU adds and
    //   multiplies, it does not divide). Float add, subtract, multiply
    //   and compare stay native, which is what ladder logic and a PID
    //   actually use. The first set named four and was right for the
    //   programs of its day; matiec's math and musl's printf each needed
    //   more (__floatsidf, __fixdfsi, __floatdidf, __truncdfsf2, ...), and
    //   a plain REAL division did too - found on the bench 2026-10-04.
    //   test_aot_xtensa.py compiles every example and holds the count at 0.
    //   64-bit multiplication, shifts, AND and OR are NOT named (WAMR's
    //   i64.common names them all): the S3 does them in a few
    //   instructions, no libgcc, and named each was a call into WAMR -
    //   5 % of a DINT loop whose overflow test multiplies in 64 bits, 11 %
    //   of a block-heavy one, measured 2026-11-26 (spec/aot-xtensa.md §2).
    //   A float square root is named (`llvm.sqrt.f32`): the FPU has no
    //   instruction for it and it left `sqrtf` in the text, once iecf
    //   computed a REAL's SQRT in single precision (2026-11-26).
    AotTarget {
        name: "esp32s3",
        args: &[
            "--target=xtensa",
            "--cpu=esp32s3",
            "--xip",
            "--size-level=0",
            "--enable-builtin-intrinsics=f64.common,\
             i64.div_s,i64.div_u,i64.rem_s,i64.rem_u,\
             f64xi32,f64xi64,f32xi64,f64_promote_f32,f32_demote_f64,\
             llvm.experimental.constrained.fdiv.f32,llvm.sqrt.f32",
        ],
        note: "ESP32-S3, Zephyr controller",
        arch: Some("xtensa"),
        icache_bytes: Some(32 * 1024),
        floats: None,
        doubles_only: None,
    },
    // Cortex-M7, TWO entries, one for each way a firmware with the FPU on
    // treats floats (wasmplc-runtime-zephyr single_image.cmake names them,
    // and the STM32F746G Discovery's firmware is the first):
    //
    //   stm32f7_fpu  thumbv7em_softfp_sp   FPU code, soft ABI ("softfp")
    //   stm32f7_vfp  thumbv7em_vfp         FPU code, hard-float ABI
    //
    // --xip, THE FPU ONES (2026-12-20), as the ESP32-S3's: the code is
    // never patched at load. The controller keeps the program in SDRAM
    // (comm_engine/platform_ram_slots.c) and runs it there, where it lies;
    // before, the loader copied the text into an arena and patched it -
    // 161 places in a small ST program, 4,166 in a Python one. Patching
    // bought 5-15% (STM32F746G Discovery, mean scan, patched -> in place:
    // ST 393 -> 414 us, Python 3.23 -> 3.71, 4.69 -> 5.34 and 9.08 ->
    // 9.87 ms) and cost a second way of loading code that only this board
    // used, code rewritten after it was checked (a signature covers what
    // runs only if nothing patches it), and a program depending on the
    // libgcc names its firmware exports. Interpreted -> AOT is still the
    // 10x it was (231 -> 23 us, 936 -> 106 us, 1650 -> 148 us; 2026-12-06).
    //
    // Named for WAMR's table: what this FPU (single precision, with
    // division, square root and rounding) has no instruction for - double
    // arithmetic and every conversion touching a double, 64-bit division
    // and remainder, float <-> 64-bit integer. Every example program, both
    // compilers, Python, and an 8,800-line ST program come out with nothing
    // to patch (tests/aot_xip_stm32f7.rs holds it there; aot_compile
    // refuses one that is not).
    //
    // NO TARGET FOR A FIRMWARE WITHOUT THE FPU (`thumbv7em`), since
    // 2026-12-20: no STM32F7 firmware is built with the FPU off, and the
    // `stm32f7` target built code that must be patched, which the firmware
    // no longer loads. Such a firmware would be sent the .wasm. A no-FPU
    // part CAN run in place: `--cpu-features=-fpregs`, never `+soft-float`.
    // With `+soft-float` WAMR's compiler emits float arithmetic as libgcc
    // calls by name whatever intrinsics are named (aot_emit_numberic.c,
    // is_targeting_soft_float); without it, `fp.common,fpxint` send every
    // float operation through WAMR's table (2026-12-20, 38 programs:
    // nothing to patch, no FPU instruction).
    //
    // WAMR CANNOT TELL THESE APART - wamrc writes the same target name and
    // flags for both - and the wrong one on a controller either
    // miscomputes without a fault (the other ABI) or faults at its first
    // float (FPU code, no FPU). So an artifact is marked after wamrc
    // (`floats`, stamp_aot_arm_floats) and the firmware refuses what it
    // cannot run (wasmplc-core/src/wasmplc_slot.h,
    // wasmplc_aot_arm_floats_refusal).
    //
    // --cpu-features here drops the FPU registers the cortex-m7 CPU name
    // would otherwise assume, so no VFP instruction reaches a core whose
    // FPU the firmware never turned on.
    // The FPU used inside functions, floats passed between them in core
    // registers. --cpu-features names the SINGLE-precision FPU the part
    // has (FPv5-SP-D16) and takes the 64-bit half away, which the
    // cortex-m7 CPU name would otherwise assume: a double-precision
    // instruction on that core is an undefined one. A REAL's arithmetic is
    // then FPU instructions, and an LREAL's stays calls into the
    // firmware's libgcc.
    //
    // Measured 2026-12-07 on the STM32F746G Discovery, a 200-iteration
    // loop, `stm32f7` code -> this, mean scan: REAL 624 -> 98 us; LREAL
    // 1122 -> 1301 us (every operand moves between the FPU's registers
    // and the core's around each libgcc call), so a program whose only
    // float arithmetic was LREAL was given `stm32f7` code instead
    // (`doubles_only`). Not since 2026-12-20: that code is patched at load,
    // and it no longer measured faster - another 200-iteration LREAL loop,
    // patched: `stm32f7` 674 us, this 654; in place, this, 742. REAL 68 us
    // patched, 70 in place.
    AotTarget {
        name: "stm32f7_fpu",
        args: &[
            "--target=thumbv7em",
            "--cpu=cortex-m7",
            "--target-abi=eabi",
            "--cpu-features=+fp-armv8d16sp,-fp64",
            "--xip",
            "--enable-builtin-intrinsics=f64.common,\
             i64.div_s,i64.div_u,i64.rem_s,i64.rem_u,\
             f64xi32,f64xi64,f32xi64,f64_promote_f32,f32_demote_f64",
        ],
        note: "STM32F7 (Cortex-M7, single-precision FPU), Zephyr controller",
        arch: Some("thumbv7em_softfp_sp"),
        icache_bytes: None,
        floats: Some(ArmFloats {
            hard_abi: false,
            uses_fpu: true,
        }),
        doubles_only: None,
    },
    // Hard-float: floats passed in FPU registers. No firmware is built
    // this way by default - softfp measured the same (REAL 98 and 98 us,
    // LREAL 1311 and 1301) and keeps one ABI - but one built with
    // CONFIG_FP_HARDABI reports `thumbv7em_vfp` and is served by this.
    AotTarget {
        name: "stm32f7_vfp",
        args: &[
            "--target=thumbv7em",
            "--cpu=cortex-m7",
            "--target-abi=eabihf",
            "--cpu-features=+fp-armv8d16sp,-fp64",
            "--xip",
            "--enable-builtin-intrinsics=f64.common,\
             i64.div_s,i64.div_u,i64.rem_s,i64.rem_u,\
             f64xi32,f64xi64,f32xi64,f64_promote_f32,f32_demote_f64",
        ],
        note: "STM32F7 (Cortex-M7, single-precision FPU, hard-float ABI), Zephyr controller",
        arch: Some("thumbv7em_vfp"),
        icache_bytes: None,
        floats: Some(ArmFloats {
            hard_abi: true,
            uses_fpu: true,
        }),
        doubles_only: None,
    },
    // THE RASPBERRY PI PICO (RP2040, Cortex-M0+): no FPU, no hardware
    // divide, no CLZ instruction - every one of those is a libgcc call in
    // LLVM's code, a relocation into the text, and an artifact the board
    // refuses. So --xip, with each routed through WAMR's own table instead:
    // the integer division and remainder (i32.common, i64.common), all
    // float arithmetic and conversion (fp.common, fpxint, and the two
    // between float and double), and the bit counts, which ARE named one by
    // one by their LLVM names (WAMR matches a single item against
    // `llvm.ctlz.i32` and so on, not `i32.clz`): MicroPython counts leading
    // zeros, and without them its code called `__clzsi2` 26 times. Measured
    // 2026-12-20/21 on a Pico: no text relocation in ST programs or the
    // MicroPython VM; an 8,800-line ST program and a Python program each
    // ran from the slot, results equal bit for bit to the interpreter's
    // and to V8's. Floats are calls either way, so no FPU mark.
    AotTarget {
        name: "rp2040",
        args: &[
            "--target=thumbv6m",
            "--cpu=cortex-m0plus",
            "--target-abi=eabi",
            "--xip",
            "--enable-builtin-intrinsics=i32.common,i64.common,fp.common,fpxint,\
             f64_promote_f32,f32_demote_f64,\
             llvm.ctlz.i32,llvm.ctlz.i64,llvm.cttz.i32,llvm.cttz.i64",
        ],
        note: "Raspberry Pi Pico (RP2040, Cortex-M0+, no FPU), Zephyr controller",
        arch: Some("thumbv6m"),
        icache_bytes: None,
        floats: Some(ArmFloats {
            hard_abi: false,
            uses_fpu: false,
        }),
        doubles_only: None,
    },
];

/// The target names, sorted: argparse's `choices=sorted(AOT_TARGETS)`.
pub const AOT_TARGET_NAMES_SORTED: [&str; 5] = ["esp32s3", "host", "rp2040", "stm32f7_fpu", "stm32f7_vfp"];

/// `AOT_TARGETS.get(name)`.
pub fn aot_target(name: &str) -> Option<&'static AotTarget> {
    AOT_TARGETS.iter().find(|t| t.name == name)
}

// Where an .aot's target info keeps the ELF header's e_machine and
// e_flags, and the marks set there (WAMR's aot_file_format: magic,
// version, then section 0 = the target info; wasmplc-core/src/wasmplc_slot.h
// reads the same bytes). FLOAT_HARD is ELF's own bit; USES_FPU is
// WasmPLC's, in bits the ARM ELF flags leave unused.
pub const AOT_E_MACHINE_AT: usize = 22;
pub const AOT_E_FLAGS_AT: usize = 28;
pub const EM_ARM: u16 = 40;
pub const EF_ARM_ABI_FLOAT_HARD: u32 = 0x400;
pub const WASMPLC_AOT_ARM_USES_FPU: u32 = 0x10000;

/// Mark what an ARM .aot does with floats, in its target info's e_flags.
///
/// wamrc copies e_flags from the object file LLVM made, which says
/// neither which calling convention the code uses nor whether it has FPU
/// instructions in it, so every Cortex-M artifact comes out with the same
/// header. A controller cannot then refuse one it cannot run: the wrong
/// ABI is silent garbage in the first REAL passed to the firmware, and
/// FPU code without an FPU is a fault at the first float. The firmware
/// checks these marks before it loads.
///
/// Refuses to mark what it does not recognise: a file that is not an ARM
/// .aot here means the target table and wamrc disagree, and a wrong mark
/// is worse than none.
pub fn stamp_aot_arm_floats(aot_path: &Path, floats: ArmFloats) -> Result<(), Exit> {
    let mut data = std::fs::read(aot_path).map_err(|e| {
        Exit::uncaught(
            super::python_behaviour::os_error_class(&e),
            super::python_behaviour::os_error_text(&e, aot_path),
        )
    })?;
    let bytes_at =
        |at: usize, n: usize| -> Vec<u8> { data.iter().skip(at).take(n).copied().collect() };
    let little = |b: &[u8]| {
        b.iter()
            .rev()
            .fold(0u64, |acc, &x| (acc << 8) | u64::from(x))
    };
    let machine = little(&bytes_at(AOT_E_MACHINE_AT, 2));
    if bytes_at(0, 4) != b"\0aot" || bytes_at(8, 4) != b"\0\0\0\0" || machine != u64::from(EM_ARM) {
        return Err(Exit::message(format!(
            "wasmplc-build: {} is not an ARM .aot - its floats cannot be marked",
            aot_path.display()
        )));
    }
    let mut flags = little(&bytes_at(AOT_E_FLAGS_AT, 4)) as u32;
    if floats.hard_abi {
        flags |= EF_ARM_ABI_FLOAT_HARD;
    }
    if floats.uses_fpu {
        flags |= WASMPLC_AOT_ARM_USES_FPU;
    }
    // The Python's slice assignment: a file shorter than the field grows.
    let new = flags.to_le_bytes();
    let end = AOT_E_FLAGS_AT + 4;
    if data.len() < end {
        data.truncate(AOT_E_FLAGS_AT.min(data.len()));
        data.extend_from_slice(&new);
    } else {
        data[AOT_E_FLAGS_AT..end].copy_from_slice(&new);
    }
    std::fs::write(aot_path, &data).map_err(|e| {
        Exit::uncaught(
            super::python_behaviour::os_error_class(&e),
            super::python_behaviour::os_error_text(&e, aot_path),
        )
    })
}

/// Why [`wasm_float_ops`] could not walk a module: the Python's ValueError.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotWalkable(pub String);

impl std::fmt::Display for NotWalkable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// How many single- and double-precision arithmetic and comparison
/// instructions a module's code holds: (f32, f64). Counted where they are
/// written, not where they run - enough to tell a program with no REAL
/// arithmetic at all from one with some. An error for a module this
/// cannot walk (an instruction it does not know the length of).
pub fn wasm_float_ops(wasm: &[u8]) -> Result<(u64, u64), NotWalkable> {
    let ends_inside = || NotWalkable("the module ends inside an instruction".into());
    let byte = |i: usize| wasm.get(i).copied().ok_or_else(ends_inside);
    let leb = |mut i: usize| -> Result<(u64, usize), NotWalkable> {
        let mut value: u64 = 0;
        let mut shift: u32 = 0;
        loop {
            let b = byte(i)?;
            i += 1;
            if shift < 64 {
                value |= u64::from(b & 0x7F) << shift;
            }
            shift += 7;
            if b < 0x80 {
                return Ok((value, i));
            }
        }
    };
    let skip = |mut i: usize| -> Result<usize, NotWalkable> {
        while byte(i)? >= 0x80 {
            i += 1;
        }
        Ok(i + 1)
    };

    let (mut f32_ops, mut f64_ops) = (0u64, 0u64);
    if wasm.len() < 4 || &wasm[..4] != b"\0asm" {
        return Err(NotWalkable("not a wasm module".into()));
    }
    let mut i = 8usize;
    while i < wasm.len() {
        let section = wasm[i];
        let (size, after) = leb(i + 1)?;
        i = after;
        let end = i.saturating_add(size as usize);
        if section == 10 {
            // the code section
            let (count, mut j) = leb(i)?;
            for _ in 0..count {
                let (body, after) = leb(j)?;
                j = after;
                let body_end = j.saturating_add(body as usize);
                let (groups, after) = leb(j)?;
                j = after;
                for _ in 0..groups {
                    // locals: count, type
                    j = skip(j)? + 1;
                }
                while j < body_end {
                    let op = byte(j)?;
                    j += 1;
                    match op {
                        0x02 | 0x03 | 0x04 | 0x0C | 0x0D | 0x10 | 0x20 | 0x21 | 0x22 | 0x23
                        | 0x24 | 0x25 | 0x26 | 0x41 | 0x42 | 0xD2 => j = skip(j)?, // one index, type or integer
                        0x0E => {
                            // br_table
                            let (targets, after) = leb(j)?;
                            j = after;
                            for _ in 0..=targets {
                                j = skip(j)?;
                            }
                        }
                        0x11 | 0x28..=0x3E => j = skip(skip(j)?)?, // call_indirect, loads, stores
                        0x3F | 0x40 | 0xD0 => j += 1,
                        0x43 => j += 4, // f32.const
                        0x44 => j += 8, // f64.const
                        0x1C => {
                            // select with types
                            let (types, after) = leb(j)?;
                            j = after.saturating_add(types as usize);
                        }
                        0xFC => {
                            let (sub, after) = leb(j)?;
                            j = after;
                            if matches!(sub, 8 | 10 | 12 | 14) {
                                j = skip(skip(j)?)?;
                            } else if sub > 7 {
                                j = skip(j)?;
                            }
                        }
                        _ if op >= 0xFB
                            || (0x06..=0x0A).contains(&op)
                            || (0x12..=0x19).contains(&op) =>
                        {
                            return Err(NotWalkable(format!(
                                "instruction 0x{op:02x} is not one this walks"
                            )));
                        }
                        _ => {}
                    }
                    if (0x5B..=0x60).contains(&op) || (0x8B..=0x98).contains(&op) {
                        f32_ops += 1;
                    } else if (0x61..=0x66).contains(&op) || (0x99..=0xA6).contains(&op) {
                        f64_ops += 1;
                    }
                }
                if j != body_end {
                    return Err(NotWalkable(
                        "a function body did not end where it says".into(),
                    ));
                }
            }
        }
        i = end;
    }
    Ok((f32_ops, f64_ops))
}

/// The target to build THIS module with, for a controller served by
/// `target`. The same one, unless that target names another for programs
/// whose float arithmetic is all double precision (`doubles_only`) and
/// this is such a program.
///
/// No target names one since 2026-12-20. `stm32f7_fpu` named `stm32f7`
/// for a program with LREAL arithmetic and no REAL arithmetic, which ran
/// 16% faster as soft code then (REAL 624 -> 98 us, LREAL 1122 -> 1301,
/// 2026-12-07); that code is patched at load, and the FPU target is not,
/// and the gain was gone when measured again (its own comment). A target
/// that runs in place must name another that does too
/// (tests/build_functions.rs). A module this cannot read keeps the target
/// it had.
pub fn aot_target_for_module(target: &str, wasm: &[u8]) -> String {
    let Some(other) = aot_target(target).and_then(|t| t.doubles_only) else {
        return target.to_owned();
    };
    match wasm_float_ops(wasm) {
        Ok((f32_ops, f64_ops)) if f64_ops > 0 && f32_ops == 0 => other.to_owned(),
        _ => target.to_owned(),
    }
}

/// `platform.machine()`: the running device's architecture, as `uname -m`
/// says it.
#[cfg(target_os = "wasi")]
fn platform_machine() -> String {
    String::new()
}

#[cfg(not(target_os = "wasi"))]
fn platform_machine() -> String {
    // SAFETY: utsname is plain data, and uname fills it.
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut name) } != 0 {
        return String::new();
    }
    let machine: Vec<u8> = name
        .machine
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&machine).into_owned()
}

/// AOT target name -> the architecture a device of that target calls
/// itself in `capabilities.artifact.arch`, in the targets' order.
///
/// The two vocabularies are genuinely different and both are load-bearing:
/// a target name says how to INVOKE wamrc ("esp32s3" carries --xip and
/// the intrinsic set), an arch says what a device ANSWERS. Deciding
/// whether this engineering server can build for a device it just probed needs the
/// mapping between them, so it is written here, once, next to the table
/// it belongs to.
pub fn aot_target_archs() -> Vec<(String, String)> {
    AOT_TARGETS
        .iter()
        .map(|t| {
            (
                t.name.to_owned(),
                t.arch.map_or_else(platform_machine, str::to_owned),
            )
        })
        .collect()
}

/// `shutil.which(name)`: the first executable file of that name on PATH.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| {
            if dir.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                dir
            }
        })
        .map(|dir| dir.join(name))
        .find(|candidate| {
            candidate
                .metadata()
                .is_ok_and(|m| m.is_file() && is_executable(&m))
        })
}

#[cfg(unix)]
fn is_executable(m: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}

/// Without permission bits (WASI): a file is one.
#[cfg(not(unix))]
fn is_executable(_: &std::fs::Metadata) -> bool {
    true
}

/// The AOT compiler, resolved matiec-style: an external the installer
/// provides, not something bundled. `WASMPLC_WAMRC_BIN` wins; otherwise
/// whatever is on PATH.
///
/// It is an external for the same reason matiec is (ARCHITECTURE.md
/// §11), plus one of its own: targeting Xtensa needs LLVM with an
/// experimental backend from Espressif's fork - an hours-long,
/// multi-gigabyte build that has no business being a build-time
/// dependency of the toolchain.
pub fn wamrc_bin() -> Option<String> {
    match std::env::var("WASMPLC_WAMRC_BIN") {
        Ok(explicit) if !explicit.is_empty() => Path::new(&explicit).exists().then_some(explicit),
        _ => which("wamrc").map(|p| p.to_string_lossy().into_owned()),
    }
}

/// How much of an artifact is code, from its AOT text section.
///
/// This is what the cache has to hold, and it is not the file size: an
/// .aot also carries data sections, tables and WasmPLC's custom sections.
/// WAMR's relocation section (aot_runtime.h, AOT_SECTION_TYPE_RELOCATION).
const AOT_SECTION_TYPE_RELOCATION: u32 = 5;

/// What an `.aot`'s code still needs patched when it is loaded: the names
/// the relocations of its read-only text point at, each once, sorted. Empty
/// for an artifact that can run where it lies - `--xip`, with every
/// operation the CPU has no instruction for routed through WAMR's table.
///
/// The section as WAMR's aot_emit_aot_file.c writes it, every field
/// little-endian and 4-aligned: a symbol table (its count, an offset per
/// symbol, the strings' total length, then the strings, each a u16 length
/// and its bytes with the NUL), then the groups, each a name (an index into
/// that table), a count and that many relocations (offset, addend, type,
/// symbol). A relocation is four u32 in a 32-bit artifact, which every
/// execute-in-place target is; this is not asked of any other. A group is
/// read-only text by its name, as WAMR's own `is_readonly_section` decides,
/// the hot functions' `.text.hot` included.
pub fn aot_text_relocations(data: &[u8]) -> Result<Vec<String>, String> {
    let short = || "the .aot ends inside its relocation section".to_owned();
    let u32_at = |at: usize| -> Result<u32, String> {
        data.get(at..at + 4)
            .map(|b| u32::from_le_bytes(b.try_into().expect("four bytes")))
            .ok_or_else(short)
    };
    let align4 = |at: usize| (at + 3) & !3;
    if data.len() < 8 || &data[..4] != b"\0aot" {
        return Err("not an .aot".into());
    }
    let mut p = 8usize;
    while p + 8 <= data.len() {
        p = align4(p);
        let (kind, size) = (u32_at(p)?, u32_at(p + 4)? as usize);
        let body = p + 8;
        if kind != AOT_SECTION_TYPE_RELOCATION {
            p = body + size;
            continue;
        }
        let mut q = body;
        let symbols = u32_at(q)? as usize;
        q += 4;
        let offsets: Vec<usize> = (0..symbols)
            .map(|i| u32_at(q + 4 * i).map(|o| o as usize))
            .collect::<Result<_, _>>()?;
        q += 4 * symbols;
        let strings_len = u32_at(q)? as usize;
        q += 4;
        let strings = q;
        q = align4(q + strings_len);
        let name = |index: usize| -> Result<String, String> {
            let at = strings + *offsets.get(index).ok_or_else(short)?;
            let len = data.get(at..at + 2).ok_or_else(short)?;
            let len = usize::from(u16::from_le_bytes([len[0], len[1]]));
            let bytes = data.get(at + 2..at + 2 + len).ok_or_else(short)?;
            Ok(String::from_utf8_lossy(bytes)
                .trim_end_matches('\0')
                .to_owned())
        };
        let groups = u32_at(q)?;
        q += 4;
        let mut found: Vec<String> = Vec::new();
        for _ in 0..groups {
            q = align4(q);
            let group_name = name(u32_at(q)? as usize)?;
            let count = u32_at(q + 4)? as usize;
            q += 8;
            let read_only = [".rel.text", ".rela.text", ".rel.ltext", ".rela.ltext", ".rela.literal"]
                .iter()
                .any(|prefix| group_name.starts_with(prefix))
                || group_name == ".text"
                || group_name == ".ltext";
            for _ in 0..count {
                if read_only {
                    found.push(name(u32_at(q + 12)? as usize)?);
                }
                q += 16;
            }
        }
        found.sort();
        found.dedup();
        return Ok(found);
    }
    Ok(Vec::new())
}

pub fn aot_text_size(aot_path: &Path) -> std::io::Result<u64> {
    let data = std::fs::read(aot_path)?;
    if data.len() < 4 || &data[..4] != b"\0aot" {
        return Ok(0);
    }
    let (mut p, mut total) = (8usize, 0u64);
    while p + 8 <= data.len() {
        let section_type = u32::from_le_bytes(data[p..p + 4].try_into().expect("four bytes"));
        let size = u32::from_le_bytes(data[p + 4..p + 8].try_into().expect("four bytes"));
        p += 8;
        if section_type == AOT_SECTION_TYPE_TEXT {
            total += u64::from(size);
        }
        p += size as usize;
    }
    Ok(total)
}

/// The shortest task interval the module declares, from its
/// wasmplc.tasks section - the deadline any statement about scan cost has
/// to be measured against.
pub fn fastest_task_us(wasm_path: &Path) -> Option<i64> {
    let bytes = std::fs::read(wasm_path).ok()?;
    let payload = read_custom_section(&bytes, "wasmplc.tasks").unwrap_or(b"[]");
    let tasks: Value = serde_json::from_slice(payload).ok()?;
    tasks
        .as_array()?
        .iter()
        .filter_map(|t| {
            t.get("interval_us")
                .and_then(Value::as_i64)
                .filter(|&n| n != 0)
        })
        .min()
}

/// Said when a program's code fits the controller's instruction cache, and
/// NOT said when it does not.
///
/// There is no useful negative here. Past the cache each scan costs more,
/// but whether that matters depends on the cycle - at the 10-100 ms
/// periods devices actually run, most such programs are entirely
/// comfortable - and the build cannot know the cycle or the scan. Saying
/// something anyway would read as "this will not work" about a program
/// that will most likely work fine, and a message that cries wolf is a
/// message people learn to skip.
///
/// If it genuinely does not fit, the controller is the one that finds out and
/// the one that acts: an absolute cadence, a count of late scans, a stop
/// on sustained overload, and a watchdog on a scan that never returns
/// (wasmplc-runtime-zephyr/spec/zephyr-controller.md §2.4). Nothing here needs to pre-empt that.
pub fn cache_fit_note(code: u64, icache: u64) -> Option<String> {
    if code > icache {
        return None;
    }
    Some(format!(
        "aot: {code} bytes of code fits the controller's {icache} byte instruction \
         cache - it runs at full speed on this platform"
    ))
}

/// Whether this wamrc has `--hot-funcs` (the WasmPLC fork's): its usage,
/// printed when it is run with no arguments, names it. Asked once per
/// wamrc path.
fn wamrc_has_hot_funcs(wamrc: &str, runner_folder: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(known) = seen.lock().ok().and_then(|m| m.get(wamrc).copied()) {
        return known;
    }
    let command = wasm_tool::command_of(wamrc, runner_folder);
    let has = wasmplc_modkit::process::Command::new(&command[0])
        .args(&command[1..])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout).contains("--hot-funcs")
                || String::from_utf8_lossy(&o.stderr).contains("--hot-funcs")
        })
        .unwrap_or(false);
    if let Ok(mut m) = seen.lock() {
        m.insert(wamrc.to_owned(), has);
    }
    has
}

/// The `--hot-funcs` a module is compiled with, for one that names its hot
/// functions and a wamrc that can place them. Public for the engineering
/// server, which runs wamrc itself: what it makes of a program is to be
/// what this makes of it.
pub fn hot_funcs_flag(wamrc: &str, runner_folder: &Path, module: &[u8]) -> Option<String> {
    let list = super::hot_funcs::hot_funcs_of(module)?;
    wamrc_has_hot_funcs(wamrc, runner_folder).then(|| format!("--hot-funcs={list}"))
}

/// Cross-compile a module for one target. False when no wamrc is
/// available - absence is reported by the caller, never guessed around.
///
/// `wamrc` overrides the resolution below. The engineering server has already
/// resolved one of its own (`settings.wamrc_bin`, which it reports in
/// `capabilities.aot_targets`), and a second resolution here could
/// disagree with what it told the Workbench - it did, silently, before
/// this parameter existed.
///
/// The custom sections are NOT optional: wamrc drops every one unless
/// each is named, and without them the artifact has no identity, no
/// symbol table and no I/O manifest - silently. WasmPLC has paid that
/// once (cf3024f), which is why the list lives in one constant.
///
/// ONE artifact shape per target. A controller runs its program from flash,
/// execute-in-place, and never copies it into RAM: the copy would buy
/// speed only for programs between the instruction cache and whatever
/// arena the part can spare, and it costs that arena permanently, on
/// every controller, whether a program needs it or not (spec/aot-xtensa.md
/// §2.1). Parts are gaining cache - an ESP32-P4 carries 512 KB of L2 -
/// so the band the copy would help is closing rather than widening.
///
/// Where the code FITS the controller's instruction cache this says so - the
/// case where the platform gives everything it has. Where it does not,
/// it says nothing: see [`cache_fit_note`].
pub fn aot_compile(
    wasm_path: &Path,
    aot_path: &Path,
    target: &str,
    quiet: bool,
    wamrc: Option<&str>,
) -> Result<bool, Exit> {
    use super::python_behaviour::{path_text, resolve};
    // wamrc reading and writing one file fails with exit 255 and no word
    // of why - `wasmplc-build st x.st -o x.aot --aot` did exactly that
    // (2026-12-05). maybe_aot no longer asks for it; nobody else may.
    if resolve(wasm_path) == resolve(aot_path) {
        return Err(Exit::uncaught(
            "ValueError",
            format!(
                "aot_compile: {} is both the module and the AOT output",
                aot_path.display()
            ),
        ));
    }
    let wamrc = match wamrc.filter(|w| !w.is_empty()) {
        Some(w) => w.to_owned(),
        None => match wamrc_bin() {
            Some(w) => w,
            None => return Ok(false),
        },
    };
    let Some(spec) = aot_target(target) else {
        return Err(Exit::message(format!(
            "wasmplc-build: unknown AOT target {} - known: {}",
            str_repr(target),
            AOT_TARGET_NAMES_SORTED.join(", ")
        )));
    };

    // IN THE OUTPUT'S DIRECTORY, not the caller's. wamrc makes a temp
    // file named relative to its working directory (`wasm-XXXXXX`,
    // aot_compiler.c), and the engineering server's is its install, which
    // the service user may not write: every AOT build on the bench Pi
    // failed with "make temp file failed" and staged the portable module
    // (2026-12-04). The output directory is one it is writing to anyway.
    let aot_resolved = resolve(aot_path);
    let out_dir = aot_resolved
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut argv = wasm_tool::command_of(&wamrc, &wasm_tool::beside_this_program());
    argv.extend(wasm_tool::wamrc_flags_of(&wamrc, target));
    argv.extend(spec.args.iter().map(|a| (*a).to_owned()));
    argv.push(format!(
        "--emit-custom-sections={}",
        WASMPLC_CUSTOM_SECTIONS.join(",")
    ));
    // A Python program's hot functions placed together (hot_funcs.rs),
    // when its wamrc can: the option is the WasmPLC fork's, and the AOT
    // file is an ordinary one either way. Without it, the same program,
    // its code wherever it lands.
    if let Ok(module) = std::fs::read(wasm_path) {
        argv.extend(hot_funcs_flag(
            &wamrc,
            &wasm_tool::beside_this_program(),
            &module,
        ));
    }
    argv.push("-o".into());
    argv.push(path_text(&aot_resolved));
    argv.push(path_text(&resolve(wasm_path)));
    run_checked(&argv, Some(&out_dir))?;
    // AN EXECUTE-IN-PLACE ARTIFACT IS NEVER PATCHED, so one that still
    // needs patching is refused here, not by the controller: wamrc writes
    // it anyway, with a warning that scrolls past, and the controller
    // turns it away at load ("cannot apply relocation to text section").
    // It happens when a program needs an operation the target's
    // --enable-builtin-intrinsics does not name.
    if spec.args.contains(&"--xip") {
        let data = std::fs::read(&aot_resolved).map_err(|e| {
            Exit::uncaught(
                super::python_behaviour::os_error_class(&e),
                super::python_behaviour::os_error_text(&e, aot_path),
            )
        })?;
        let left = aot_text_relocations(&data).map_err(|why| {
            Exit::message(format!("wasmplc-build: {}: {why}", aot_path.display()))
        })?;
        if !left.is_empty() {
            let _ = std::fs::remove_file(&aot_resolved);
            return Err(Exit::message(format!(
                "wasmplc-build: the {target} code would need patching at load, for {} - \
                 the controller runs it in place and never patches it. Name the operation \
                 in this target's --enable-builtin-intrinsics (wasmplc-toolchain/wasmplc-build/src/build/aot.rs)",
                left.join(", ")
            )));
        }
    }
    if let Some(floats) = spec.floats {
        stamp_aot_arm_floats(aot_path, floats)?;
    }

    if let Some(icache) = spec.icache_bytes {
        if !quiet {
            let code = aot_text_size(aot_path).map_err(|e| {
                Exit::uncaught(
                    super::python_behaviour::os_error_class(&e),
                    super::python_behaviour::os_error_text(&e, aot_path),
                )
            })?;
            if let Some(note) = cache_fit_note(code, icache) {
                print(&note);
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorted_names_are_the_table_sorted() {
        let mut names: Vec<&str> = AOT_TARGETS.iter().map(|t| t.name).collect();
        names.sort();
        assert_eq!(names, AOT_TARGET_NAMES_SORTED);
    }

    /// A relocation section as WAMR writes one: `names` its symbol table,
    /// `groups` each a group's name and its relocations' symbols, by index.
    fn aot_with_relocations(names: &[&str], groups: &[(u32, &[u32])]) -> Vec<u8> {
        let mut body: Vec<u8> = Vec::new();
        body.extend((names.len() as u32).to_le_bytes());
        let (mut strings, mut offsets) = (Vec::new(), Vec::new());
        for name in names {
            offsets.push(strings.len() as u32);
            strings.extend(((name.len() + 1) as u16).to_le_bytes());
            strings.extend(name.as_bytes());
            strings.push(0);
            if strings.len() % 2 == 1 {
                strings.push(0);
            }
        }
        for offset in offsets {
            body.extend(offset.to_le_bytes());
        }
        body.extend((strings.len() as u32).to_le_bytes());
        body.extend(&strings);
        while body.len() % 4 != 0 {
            body.push(0);
        }
        body.extend((groups.len() as u32).to_le_bytes());
        for (name, symbols) in groups {
            body.extend(name.to_le_bytes());
            body.extend((symbols.len() as u32).to_le_bytes());
            for symbol in *symbols {
                for field in [0x40u32, 0, 10, *symbol] {
                    body.extend(field.to_le_bytes());
                }
            }
        }
        let mut data = b"\0aot".to_vec();
        data.extend(5u32.to_le_bytes()); // version
        data.extend(AOT_SECTION_TYPE_TEXT.to_le_bytes());
        data.extend(4u32.to_le_bytes());
        data.extend([0u8; 4]);
        data.extend(AOT_SECTION_TYPE_RELOCATION.to_le_bytes());
        data.extend((body.len() as u32).to_le_bytes());
        data.extend(body);
        data
    }

    #[test]
    fn text_relocations_name_what_the_code_would_need_patched() {
        let names = [".rel.text", "__aeabi_dadd", ".rel.data", "aot_func#1", ".rel.text.hot"];
        let data = aot_with_relocations(&names, &[(0, &[1, 1]), (2, &[3]), (4, &[3])]);
        assert_eq!(
            aot_text_relocations(&data),
            Ok(vec!["__aeabi_dadd".to_owned(), "aot_func#1".to_owned()])
        );
        // Data relocations alone are an artifact that runs in place.
        let data = aot_with_relocations(&names, &[(2, &[3])]);
        assert_eq!(aot_text_relocations(&data), Ok(Vec::new()));
        assert!(aot_text_relocations(b"\0asm\x01\0\0\0").is_err());
        assert!(aot_text_relocations(&aot_with_relocations(&names, &[(0, &[1])])[..60]).is_err());
    }

    #[test]
    fn the_esp32s3_intrinsics_are_one_flag() {
        let flag = aot_target("esp32s3").unwrap().args[4];
        assert_eq!(
            flag,
            "--enable-builtin-intrinsics=f64.common,i64.div_s,i64.div_u,i64.rem_s,i64.rem_u,\
             f64xi32,f64xi64,f32xi64,f64_promote_f32,f32_demote_f64,\
             llvm.experimental.constrained.fdiv.f32,llvm.sqrt.f32"
        );
    }

    #[test]
    fn float_ops_count_a_small_module() {
        // (module (func (result f32) f32.const 1 f32.const 2 f32.add))
        let wasm = [
            0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // header
            0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7d, // type section
            0x03, 0x02, 0x01, 0x00, // function section
            0x0a, 0x0f, 0x01, 0x0d, 0x00, 0x43, 0x00, 0x00, 0x80, 0x3f, 0x43, 0x00, 0x00, 0x00,
            0x40, 0x92, 0x0b,
        ];
        assert_eq!(wasm_float_ops(&wasm), Ok((1, 0)));
        assert_eq!(aot_target_for_module("stm32f7_fpu", &wasm), "stm32f7_fpu");
        assert!(wasm_float_ops(b"nope").is_err());
        assert!(wasm_float_ops(&wasm[..wasm.len() - 3]).is_err());
    }

    #[test]
    fn cache_note_only_when_it_fits() {
        assert!(cache_fit_note(40000, 32768).is_none());
        assert_eq!(
            cache_fit_note(100, 32768).unwrap(),
            "aot: 100 bytes of code fits the controller's 32768 byte instruction cache - it runs at full speed on this platform"
        );
    }
}
