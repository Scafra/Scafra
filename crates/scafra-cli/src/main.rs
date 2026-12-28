#![deny(unsafe_code)]

mod add;
mod api;
mod ci;
mod cli;
mod commands;
mod contract;
mod doctor;
mod expand;
mod explain;
mod filesystem;
mod frontend;
mod generate;
mod generator;
mod hot;
mod import;
mod kubernetes;
mod package;
mod project;
mod templates;
mod upgrade;
mod watch;

fn main() -> anyhow::Result<()> {
    quiet_when_output_is_closed();
    commands::run(cli::parse().command)
}

/// `scafra explain config | head` closes the output before everything is
/// written. That is no mistake of the command, so it ends quietly. Rust ignores
/// SIGPIPE, and `println!` then panics with this message of the standard
/// library; every other panic is reported as before.
fn quiet_when_output_is_closed() {
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        if is_closed_output_panic(message) {
            std::process::exit(0);
        }
        report(info);
    }));
}

/// Such as `failed printing to stdout: Broken pipe (os error 32)`. The text of
/// the error depends on the system and its language; the number does not.
fn is_closed_output_panic(message: &str) -> bool {
    message
        .strip_prefix("failed printing to stdout")
        .and_then(|rest| rest.strip_suffix(')'))
        .and_then(|rest| rest.rsplit_once("(os error "))
        .and_then(|(_, code)| code.parse::<i32>().ok())
        .is_some_and(|code| {
            std::io::Error::from_raw_os_error(code).kind() == std::io::ErrorKind::BrokenPipe
        })
}

#[cfg(test)]
mod tests;
