use std::process::{Command, Stdio};

/// `scafra explain SCF0101 | head -1` closes the output early. The reader is
/// closed before the command starts, so every write fails.
#[test]
fn a_closed_output_ends_the_command_quietly() {
    for arguments in [&["explain", "SCF0101"][..], &["catalog"]] {
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let result = Command::new(env!("CARGO_BIN_EXE_scafra"))
            .args(arguments)
            .stdout(writer)
            .stderr(Stdio::piped())
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(result.status.success(), "{arguments:?}: {stderr}");
        assert!(stderr.is_empty(), "{arguments:?}: {stderr}");
    }
}
