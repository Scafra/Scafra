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
    commands::run(cli::parse().command)
}

#[cfg(test)]
mod tests;
