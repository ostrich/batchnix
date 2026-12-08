use std::fs;
use std::io::{Read, Seek, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

static NEXT: AtomicUsize = AtomicUsize::new(0);
pub(super) fn binary() -> std::ffi::OsString {
    std::env::var_os("BATCHNIX_TEST_BINARY")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_batchnix").into())
}

pub(super) struct Fixture(pub(super) PathBuf);

impl Fixture {
    pub(super) fn new() -> Self {
        let directory = std::env::temp_dir().join(format!(
            "batchnix-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    pub(super) fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    pub(super) fn run(&self, arguments: &[&str]) -> Output {
        self.run_with_input(arguments, b"")
    }

    pub(super) fn run_with_input(&self, arguments: &[&str], input: &[u8]) -> Output {
        let mut stdin = tempfile::tempfile().unwrap();
        stdin.write_all(input).unwrap();
        stdin.rewind().unwrap();
        let mut stdout = tempfile::tempfile().unwrap();
        let mut stderr = tempfile::tempfile().unwrap();
        let mut command = Command::new(binary());
        command
            .current_dir(&self.0)
            .args(arguments)
            .stdin(stdin)
            .stdout(stdout.try_clone().unwrap())
            .stderr(stderr.try_clone().unwrap());
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if matches!(
                name.as_str(),
                "BATCHNIX_ENCODING"
                    | "COPYCMD"
                    | "DIRCMD"
                    | "ERRORLEVEL"
                    | "MORE"
                    | "PROMPT"
                    | "RANDOM"
                    | "TIME"
            ) {
                command.env_remove(key);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command.spawn().unwrap_or_else(|error| {
            panic!("could not launch {arguments:?} in {:?}: {error}", self.0)
        });
        let deadline = Instant::now() + Duration::from_secs(12);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break Some(status);
            }
            if Instant::now() >= deadline {
                kill_child_tree(&mut child);
                break None;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let read = |file: &mut fs::File| {
            let mut bytes = Vec::new();
            file.rewind().unwrap();
            file.read_to_end(&mut bytes).unwrap();
            bytes
        };
        let stdout = read(&mut stdout);
        let stderr = read(&mut stderr);
        let status = status.unwrap_or_else(|| {
            panic!(
                "timed out running {arguments:?} in {:?}\nstdout: {}\nstderr: {}",
                self.0,
                String::from_utf8_lossy(&stdout),
                String::from_utf8_lossy(&stderr),
            )
        });
        Output {
            status,
            stdout,
            stderr,
        }
    }
}

fn kill_child_tree(child: &mut Child) {
    #[cfg(unix)]
    let mut killer = {
        let mut killer = Command::new("/bin/kill");
        killer.args(["-KILL", "--", &format!("-{}", child.id())]);
        killer
    };
    #[cfg(windows)]
    let mut killer = {
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let mut killer = Command::new(system.join("System32/taskkill.exe"));
        killer.args(["/F", "/T", "/PID", &child.id().to_string()]);
        killer
    };
    let _ = killer
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = child.kill();
    let _ = child.wait();
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(super) fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_owned())
        .unwrap()
        .replace("\r\n", "\n")
}

pub(super) fn expect(output: &Output, code: i32, stdout: &str) {
    assert_eq!(text(&output.stderr), "", "{output:?}");
    assert_eq!(output.status.code(), Some(code), "{output:?}");
    assert_eq!(text(&output.stdout), stdout);
}
