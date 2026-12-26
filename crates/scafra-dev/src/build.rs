//! Builds the application and keeps what went wrong.

use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{self, JoinHandle},
    time::Duration,
};

/// Names the file with the errors of the last build, for the running
/// application.
pub const BUILD_ERRORS: &str = "SCAFRA_DEV_BUILD_ERRORS";

/// The errors of the last build of a project.
#[derive(Debug, Clone)]
pub struct BuildErrors {
    root: PathBuf,
    file: PathBuf,
}

impl BuildErrors {
    /// Keeps the errors in `target/scafra` below the project.
    pub fn of(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            file: root.join("target/scafra/build-errors.txt"),
        }
    }

    /// The file with the errors.
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Runs `cargo build`. Its output is shown as usual and kept when it fails.
    pub fn build(&self) -> io::Result<bool> {
        let mut child = Command::new("cargo")
            .arg("build")
            .current_dir(&self.root)
            // Cargo thinks that nobody is looking when the output is read.
            .env("CARGO_TERM_COLOR", "always")
            .stderr(Stdio::piped())
            .spawn()?;
        let mut kept = Vec::new();
        if let Some(mut output) = child.stderr.take() {
            let mut buffer = [0; 4096];
            loop {
                let read = output.read(&mut buffer)?;
                if read == 0 {
                    break;
                }
                io::stderr().write_all(&buffer[..read])?;
                kept.extend_from_slice(&buffer[..read]);
            }
        }
        let succeeded = child.wait()?.success();
        if succeeded {
            self.clear();
        } else {
            if let Some(directory) = self.file.parent() {
                fs::create_dir_all(directory)?;
            }
            fs::write(&self.file, without_colors(&String::from_utf8_lossy(&kept)))?;
        }
        Ok(succeeded)
    }

    /// `None` when the last build succeeded.
    pub fn read(&self) -> Option<String> {
        fs::read_to_string(&self.file).ok()
    }

    /// Forgets the errors.
    pub fn clear(&self) {
        // There is nothing to remove after a build that succeeded.
        let _ = fs::remove_file(&self.file);
    }
}

/// Shows the errors on the port of the application while there is no version of
/// it to run.
#[derive(Debug)]
pub struct ErrorServer {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ErrorServer {
    /// Shows the errors at this address until it is dropped.
    pub fn start(address: (&str, u16), errors: BuildErrors) -> io::Result<Self> {
        let listener = TcpListener::bind(address)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            while !stopped.load(Ordering::Relaxed) {
                match listener.accept() {
                    // A client that goes away is no problem of the developer.
                    Ok((stream, _)) => drop(answer(stream, &errors)),
                    Err(_) => thread::sleep(Duration::from_millis(50)),
                }
            }
        });
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for ErrorServer {
    /// The port is free again afterwards.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(mut stream: TcpStream, errors: &BuildErrors) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut request = [0; 8192];
    let _ = stream.read(&mut request)?;
    let page = error_page(&errors.read().unwrap_or_default());
    write!(
        stream,
        "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/html; charset=utf-8\r\n\
         content-length: {}\r\nx-scafra-build: failed\r\ncache-control: no-store\r\nconnection: close\r\n\r\n{page}",
        page.len()
    )
}

fn without_colors(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character != '\u{1b}' {
            plain.push(character);
            continue;
        }
        // `ESC [ ... letter`
        for character in characters.by_ref() {
            if character.is_ascii_alphabetic() {
                break;
            }
        }
    }
    plain
}

/// A page with the output of the compiler. It looks for a new version every
/// second, and stops showing the errors when they are gone.
pub fn error_page(errors: &str) -> String {
    let start = errors.find("error").unwrap_or_default();
    // Warnings and progress come before the first error.
    let (_, shown) = errors.split_at(start);
    let mut blocks = String::new();
    for block in shown.split("\n\n").filter(|block| !block.trim().is_empty()) {
        let own = block.contains("Scafra") || block.contains("scafra explain");
        let class = if own { " class=\"own\"" } else { "" };
        blocks.push_str(&format!("<pre{class}>{}</pre>\n", escape(block)));
    }
    include_str!("errors.html").replace("<!--ERRORS-->", &blocks)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_shows_errors_as_text() {
        let page = error_page(
            "warning: unused\n\nerror: Scafra graph is missing `Arc<Clock>`\n --> src/main.rs:1\n\nerror: <script>",
        );
        assert!(page.contains("class=\"own\""), "{page}");
        assert!(page.contains("Arc&lt;Clock&gt;"));
        assert!(!page.contains("error: <script>"));
        assert!(!page.contains("warning: unused"));
    }

    #[test]
    fn colors_are_removed() {
        assert_eq!(
            without_colors("\u{1b}[1m\u{1b}[91merror\u{1b}[0m: x"),
            "error: x"
        );
    }
}
