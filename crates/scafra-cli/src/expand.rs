//! `scafra expand` shows the generated graph of an application.

use std::{
    env, fs,
    io::Write,
    process::{self, Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{bail, Context, Result};

/// The macro writes its code to this file. Cargo knows that the program
/// depends on the variable, so a new name always gives fresh code.
const OUTPUT_VARIABLE: &str = "SCAFRA_EXPAND";

pub(crate) fn expand(bin: Option<&str>, as_json: bool) -> Result<()> {
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let file = env::temp_dir().join(format!("scafra-expand-{}-{time}.rs", process::id()));
    let mut cargo = Command::new("cargo");
    cargo.arg("check").env(OUTPUT_VARIABLE, &file);
    if let Some(bin) = bin {
        cargo.args(["--bin", bin]);
    }
    let status = cargo.status().context("could not start cargo check")?;
    let source = fs::read_to_string(&file);
    // The code is also shown when the application does not compile, which is
    // when it helps the most.
    let _ = fs::remove_file(&file);
    let Ok(source) = source else {
        bail!("no program with `#[scafra::main]` was compiled here");
    };
    let source = format(&source).unwrap_or(source);
    if as_json {
        println!(
            "{}",
            serde_json::json!({"code": source, "compiles": status.success()})
        );
    } else {
        print!("{source}");
    }
    if !status.success() {
        process::exit(status.code().unwrap_or(1));
    }
    Ok(())
}

/// `None` when rustfmt is not installed.
fn format(source: &str) -> Option<String> {
    let mut rustfmt = Command::new("rustfmt")
        .args(["--edition", "2021", "--emit", "stdout"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut input = rustfmt.stdin.take()?;
    let text = source.to_owned();
    // rustfmt can start to write before it has read everything.
    let writer = std::thread::spawn(move || input.write_all(text.as_bytes()));
    let output = rustfmt.wait_with_output().ok()?;
    writer.join().ok()?.ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8(output.stdout).ok())
        .flatten()
}
