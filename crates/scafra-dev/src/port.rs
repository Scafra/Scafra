//! Keeps the port open while one version of the application follows another.

use std::{
    fs,
    net::{SocketAddr, TcpListener},
    path::{Path, PathBuf},
    process::{Child, Command},
    thread,
    time::{Duration, Instant},
};

/// Names the file where the application says what it listens on.
const LISTENING: &str = "SCAFRA_DEV_LISTENING";
/// Set when the standard input of the application is a port.
const GIVEN: &str = "SCAFRA_DEV_PORT_GIVEN";

/// How long the requests of the old version have.
const PATIENCE: Duration = Duration::from_millis(500);

/// The port of the application that is being developed.
///
/// The very first version opens it. Those that follow get it from here, so
/// whoever calls between two of them waits a moment instead of being refused.
/// On Windows each version opens it again.
#[derive(Debug)]
pub struct DevPort {
    file: PathBuf,
    address: Option<SocketAddr>,
    held: Option<TcpListener>,
}

impl DevPort {
    /// The port of the project in this folder.
    pub fn of(root: &Path) -> Self {
        Self {
            file: root.join("target/scafra/listening"),
            address: None,
            held: None,
        }
    }

    /// Gives the port to the next version. Call it when the old one is gone.
    pub fn give(&mut self, command: &mut Command) {
        self.follow();
        self.hold();
        command.env(LISTENING, &self.file);
        #[cfg(unix)]
        if let Some(copy) = self.held.as_ref().and_then(|held| held.try_clone().ok()) {
            command
                .env(GIVEN, "1")
                .stdin(std::os::fd::OwnedFd::from(copy));
            return;
        }
        self.held = None;
        command.env_remove(GIVEN);
    }

    /// Gives up a port that the application no longer uses, because its
    /// configuration was changed. Call it now and then.
    pub fn follow(&mut self) {
        let said = fs::read_to_string(&self.file)
            .ok()
            .and_then(|text| text.parse().ok());
        if said.is_some() && said != self.address {
            self.address = said;
            self.held = None;
        }
    }

    /// Lets go of the port, because the application stopped by itself. The next
    /// version opens it again, as if it was the first.
    pub fn release(&mut self) {
        self.held = None;
        self.address = None;
        let _ = fs::remove_file(&self.file);
    }

    fn hold(&mut self) {
        if self.held.is_none() {
            // Another program may have it now. The application reports that.
            self.held = self.address.and_then(|at| TcpListener::bind(at).ok());
        }
    }

    /// Ends the old version. It may answer what it has begun.
    pub fn end(&mut self, child: Child) {
        self.follow();
        end(child, || self.hold());
    }
}

fn end(mut child: Child, mut meanwhile: impl FnMut()) {
    let asked = cfg!(unix)
        && Command::new("kill")
            .arg(child.id().to_string())
            .status()
            .is_ok_and(|status| status.success());
    let begin = Instant::now();
    while asked && begin.elapsed() < PATIENCE {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        meanwhile();
        thread::sleep(Duration::from_micros(100));
    }
    // It may have ended just now.
    let _ = child.kill();
    let _ = child.wait();
}

/// In the application: the port that was given to it, if it is this one.
pub fn given(address: SocketAddr) -> Option<TcpListener> {
    std::env::var_os(GIVEN)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let input = std::io::stdin().as_fd().try_clone_to_owned().ok()?;
        let listener = TcpListener::from(input);
        let found = listener.local_addr().ok()?;
        let same = found.ip() == address.ip() && [0, found.port()].contains(&address.port());
        same.then_some(listener)
    }
    #[cfg(not(unix))]
    {
        let _ = address;
        None
    }
}

/// In the application: says what it listens on.
pub fn listening(address: SocketAddr) {
    if let Some(file) = std::env::var_os(LISTENING).map(PathBuf::from) {
        if let Some(folder) = file.parent() {
            let _ = fs::create_dir_all(folder);
        }
        // Without it, the next version opens the port itself.
        let _ = fs::write(file, address.to_string());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        io::Read,
        net::TcpStream,
        process::Stdio,
        sync::atomic::{AtomicU32, Ordering},
    };

    use super::*;

    fn folder() -> PathBuf {
        static NUMBER: AtomicU32 = AtomicU32::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!("scafra-port-{}-{number}", std::process::id()))
    }

    /// Says a free port in the file and gives it with `command`. Between
    /// finding a port and holding it, another program on the computer may take
    /// it, and then `give` rightly holds nothing; another port is tried.
    fn give_a_free_port(port: &mut DevPort, command: &mut Command) -> SocketAddr {
        fs::create_dir_all(port.file.parent().unwrap()).unwrap();
        for _ in 0..20 {
            let free = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = free.local_addr().unwrap();
            drop(free);
            fs::write(&port.file, address.to_string()).unwrap();
            port.give(command);
            if port.held.is_some() {
                return address;
            }
        }
        panic!("no free port could be held");
    }

    #[test]
    fn a_port_is_kept_between_two_versions() {
        let root = folder();
        let mut port = DevPort::of(&root);
        // Nothing is known before the first version has said it.
        let mut first = Command::new("true");
        port.give(&mut first);
        assert!(port.held.is_none());

        let mut second = Command::new("sh");
        let address = give_a_free_port(&mut port, &mut second);
        // Nobody has accepted, and still nobody is refused.
        let mut waiting = TcpStream::connect(address).unwrap();
        let mut child = second
            .args([
                "-c",
                "test -S /dev/stdin && echo \"$SCAFRA_DEV_PORT_GIVEN\"",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        child
            .stdout
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        child.wait().unwrap();
        assert_eq!(said.trim(), "1");

        port.release();
        // The commands have copies until they are gone.
        drop((first, second));
        assert!(waiting.read(&mut [0]).map_or(true, |read| read == 0));
        assert!(TcpStream::connect(address).is_err());

        // The configuration names another port now.
        give_a_free_port(&mut port, &mut Command::new("true"));
        fs::write(&port.file, "127.0.0.1:1").unwrap();
        port.follow();
        assert!(port.held.is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_old_version_may_finish() {
        let begin = Instant::now();
        let polite = Command::new("sleep").arg("30").spawn().unwrap();
        end(polite, || ());
        assert!(begin.elapsed() < PATIENCE);
        let stubborn = Command::new("sh")
            .args(["-c", "trap '' TERM; while :; do sleep 1; done"])
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(100));
        end(stubborn, || ());
        assert!(begin.elapsed() < Duration::from_secs(5));
    }
}
