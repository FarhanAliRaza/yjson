//! Probes the CPython object layout the writers read, as build.sh does for Mojo.
//!
//! It compiles `../src/layout_probe.c` with the headers of the target
//! interpreter, runs it, and writes each `NAME=value` line as a `usize`
//! constant. `PYO3_PYTHON` selects the interpreter (`python3` by default).
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=../src/layout_probe.c");
    println!("cargo:rerun-if-changed=../src/decoder_api.h");
    println!("cargo:rerun-if-env-changed=PYO3_PYTHON");
    let python = env::var("PYO3_PYTHON").unwrap_or_else(|_| "python3".into());
    let include = Command::new(&python)
        .args(["-c", "import sysconfig; print(sysconfig.get_path('include'))"])
        .output()
        .expect("cannot run the Python interpreter");
    assert!(include.status.success(), "cannot read the include path of {python}");
    let include = String::from_utf8(include.stdout).unwrap();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let probe = out.join("layout_probe");
    let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
    let status = Command::new(cc)
        .arg("-I")
        .arg(include.trim())
        .arg("../src/layout_probe.c")
        .arg("-o")
        .arg(&probe)
        .status()
        .expect("cannot run the C compiler");
    assert!(status.success(), "cannot compile src/layout_probe.c");
    let text = Command::new(&probe).output().expect("cannot run the layout probe");
    let mut code = String::new();
    for line in String::from_utf8(text.stdout).unwrap().lines() {
        let (name, value) = line.split_once('=').expect("NAME=value");
        code.push_str(&format!("pub const {}: usize = {};\n", name.trim_start_matches("YJSON_"), value));
    }
    fs::write(out.join("layout.rs"), code).unwrap();
}
