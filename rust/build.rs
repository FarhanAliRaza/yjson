//! Builds the C part of the module and probes the CPython object layout.
//!
//! `../src/layout_probe.c` is compiled with the headers of the target
//! interpreter and run. Each `NAME=value` line becomes a `usize` constant for
//! the Rust writers and a `-D` definition for `../src/python_api.c`, which
//! checks the values again with `_Static_assert`. `PYO3_PYTHON` selects the
//! interpreter (`python3` by default).
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    for file in
        ["layout_probe.c", "python_api.c", "decoder_api.c", "decoder_api.h", "decoder_powers.c", "decoder_powers.h"]
    {
        println!("cargo:rerun-if-changed=../src/{file}");
    }
    println!("cargo:rerun-if-changed=../pyproject.toml");
    println!("cargo:rerun-if-env-changed=PYO3_PYTHON");
    let python = env::var("PYO3_PYTHON").unwrap_or_else(|_| "python3".into());
    let include = Command::new(&python)
        .args(["-c", "import sysconfig; print(sysconfig.get_path('include'))"])
        .output()
        .expect("cannot run the Python interpreter");
    assert!(include.status.success(), "cannot read the include path of {python}");
    let include = String::from_utf8(include.stdout).unwrap().trim().to_string();
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let probe = out.join("layout_probe");
    let compiler = cc::Build::new().get_compiler();
    let status = compiler
        .to_command()
        .arg("-I")
        .arg(&include)
        .arg("../src/layout_probe.c")
        .arg("-o")
        .arg(&probe)
        .status()
        .expect("cannot run the C compiler");
    assert!(status.success(), "cannot compile src/layout_probe.c");
    let text = Command::new(&probe).output().expect("cannot run the layout probe");
    let text = String::from_utf8(text.stdout).unwrap();

    // yjson.__version__ comes from pyproject.toml.
    let project = fs::read_to_string("../pyproject.toml").expect("cannot read pyproject.toml");
    let version = project
        .lines()
        .find_map(|line| line.strip_prefix("version = "))
        .expect("pyproject.toml has no version")
        .trim()
        .trim_matches('"')
        .to_string();

    let mut shim = cc::Build::new();
    shim.include(&include).opt_level(3).warnings(true).extra_warnings(true).flag("-Werror");
    shim.define("YJSON_VERSION", Some(format!("\"{version}\"").as_str()));
    let mut code = String::new();
    for line in text.lines() {
        let (name, value) = line.split_once('=').expect("NAME=value");
        shim.define(name, Some(value));
        code.push_str(&format!("pub const {}: usize = {};\n", name.trim_start_matches("YJSON_"), value));
    }
    fs::write(out.join("layout.rs"), code).unwrap();
    shim.file("../src/python_api.c").file("../src/decoder_api.c").file("../src/decoder_powers.c");
    shim.compile("yjson_shim");
}
