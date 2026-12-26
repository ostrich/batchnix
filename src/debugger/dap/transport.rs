//! DAP framing and the private connection to an interpreter with real stdio.
//! The adapter alone writes the protocol stream and assigns sequence numbers.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use interprocess::local_socket::{ListenerNonblockingMode, ListenerOptions, Stream, prelude::*};
use serde_json::{Value, json};

use super::{Adapter, capabilities, event, response};

const KEY: &str = "BATCHNIX_DAP_SESSION";

pub(super) fn read(input: &mut impl BufRead) -> io::Result<Value> {
    let mut len = None;
    let mut remaining = 8192;
    loop {
        let mut header = String::new();
        let bytes = input.by_ref().take(remaining).read_line(&mut header)?;
        if bytes == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        remaining -= bytes as u64;
        if header == "\r\n" {
            break;
        }
        let (name, value) = header
            .split_once(':')
            .ok_or_else(|| io::Error::other("Invalid DAP header"))?;
        if name.eq_ignore_ascii_case("Content-Length") {
            if len.is_some() {
                return Err(io::Error::other("Duplicate Content-Length"));
            }
            len = value
                .trim()
                .parse::<usize>()
                .ok()
                .filter(|n| *n <= 16 * 1024 * 1024);
            if len.is_none() {
                return Err(io::Error::other("Invalid Content-Length"));
            }
        }
    }
    let mut bytes = vec![0; len.ok_or_else(|| io::Error::other("Missing Content-Length"))?];
    input.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

pub(super) fn write(mut output: impl Write, message: &Value) -> io::Result<()> {
    let bytes = serde_json::to_vec(message)?;
    write!(output, "Content-Length: {}\r\n\r\n", bytes.len())?;
    output.write_all(&bytes)?;
    output.flush()
}

fn endpoint(location: &str) -> io::Result<interprocess::local_socket::Name<'_>> {
    #[cfg(unix)]
    {
        location.to_fs_name::<interprocess::local_socket::GenericFilePath>()
    }
    #[cfg(windows)]
    {
        location.to_ns_name::<interprocess::local_socket::GenericNamespaced>()
    }
}

enum Packet {
    Client(Value),
    Worker(Value),
    Output(Value),
    End,
    Closed,
}

struct Proxy {
    seq: usize,
    rx: mpsc::Receiver<Packet>,
    tx: mpsc::Sender<Packet>,
}

impl Proxy {
    fn send(&mut self, mut packet: Value) -> io::Result<()> {
        self.seq += 1;
        packet["seq"] = json!(self.seq);
        write(io::stdout().lock(), &packet)
    }

    fn client(&self) -> io::Result<Value> {
        match self.rx.recv() {
            Ok(Packet::Client(message)) => Ok(message),
            _ => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }

    fn spawn(
        &mut self,
        options: &Value,
        address: &str,
        key: &str,
        terminal: bool,
    ) -> io::Result<Option<Child>> {
        let exe = std::env::current_exe()?;
        let cwd = options["cwd"]
            .as_str()
            .map(std::path::PathBuf::from)
            .unwrap_or(std::env::current_dir()?);
        if !cwd.is_dir() {
            return Err(io::Error::other("Invalid working directory"));
        }
        if terminal {
            // Send only adapter-generated arguments through the terminal's
            // shell. User-supplied script text travels over the control socket.
            self.send(json!({"type":"request","command":"runInTerminal","arguments":{
                "kind":"integrated","title":"Batchnix","cwd":cwd,"args":[exe,"--debug-worker",address],"env":{(KEY):key}
            }}))?;
            let reply = self.client()?;
            if reply["type"] != "response"
                || reply["request_seq"] != self.seq
                || reply["success"] != true
            {
                return Err(io::Error::other(
                    "Client could not start the integrated terminal",
                ));
            }
            return Ok(None);
        }
        let mut child = Command::new(exe)
            .args(["--debug-worker", address])
            .env(KEY, key)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        self.capture(child.stdout.take().unwrap(), "stdout");
        self.capture(child.stderr.take().unwrap(), "stderr");
        Ok(Some(child))
    }

    fn capture(&self, mut input: impl Read + Send + 'static, category: &'static str) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let mut buf = [0; 8192];
            while let Ok(n) = input.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]);
                if tx
                    .send(Packet::Output(event(
                        "output",
                        json!({"category":category,"output":text}),
                    )))
                    .is_err()
                {
                    break;
                }
            }
            let _ = tx.send(Packet::Closed);
        });
    }

    fn launch(&mut self, init: &Value, launch: &Value) -> io::Result<()> {
        let options = &launch["arguments"];
        let terminal = match options["console"].as_str().unwrap_or("internalConsole") {
            "integratedTerminal" if init["supportsRunInTerminalRequest"] == true => true,
            "internalConsole" => false,
            _ => return Err(io::Error::other("Unsupported debug console")),
        };
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
        let key = format!("{:032x}", u128::from_le_bytes(bytes));
        #[cfg(unix)]
        let directory = tempfile::Builder::new()
            .prefix("bn-")
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .tempdir_in("/tmp")?;
        #[cfg(unix)]
        let address = directory
            .path()
            .join("control")
            .to_string_lossy()
            .into_owned();
        #[cfg(windows)]
        let address = format!(
            "batchnix-{}",
            getrandom::u64().map_err(|e| io::Error::other(e.to_string()))?
        );
        let listener = ListenerOptions::new()
            .name(endpoint(&address)?)
            .nonblocking(ListenerNonblockingMode::Accept)
            .create_sync()?;
        let mut child = self.spawn(options, &address, &key, terminal)?;
        let start = std::time::Instant::now();
        let socket = loop {
            match listener.accept() {
                Ok(s) => break s,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if start.elapsed() > Duration::from_secs(15)
                        || child
                            .as_mut()
                            .is_some_and(|p| p.try_wait().ok().flatten().is_some())
                    {
                        if let Some(p) = &mut child {
                            let _ = p.kill();
                            let _ = p.wait();
                        }
                        return Err(io::Error::other("Interpreter failed to connect"));
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        };
        drop(listener);
        // BSD sockets may inherit O_NONBLOCK from the listening socket.
        socket.set_nonblocking(false)?;
        let socket = Arc::new(socket);
        let mut reader = BufReader::new(&*socket);
        if read(&mut reader)?["key"] != key {
            return Err(io::Error::other("Invalid worker handshake"));
        }
        write(&*socket, &json!({"init":init,"launch":launch}))?;
        let tx = self.tx.clone();
        let receive = socket.clone();
        thread::spawn(move || {
            let mut input = BufReader::new(&*receive);
            while let Ok(message) = read(&mut input) {
                if tx.send(Packet::Worker(message)).is_err() {
                    return;
                }
            }
            let _ = tx.send(Packet::End);
        });
        self.relay(socket, child)
    }

    fn relay(&mut self, socket: Arc<Stream>, mut child: Option<Child>) -> io::Result<()> {
        let mut pipes = if child.is_some() { 2 } else { 0 };
        let mut exit = None;
        let mut done = false;
        let mut disconnected = false;
        loop {
            // A detached START process can retain a pipe after the script
            // exits. Only wait briefly for trailing console output.
            let packet = if done || disconnected {
                self.rx.recv_timeout(Duration::from_millis(500)).ok()
            } else {
                self.rx.recv().ok()
            };
            match packet {
                Some(Packet::Client(value)) if !done => {
                    write(&*socket, &value)?;
                }
                Some(Packet::Worker(msg)) if msg["event"] == "exited" => exit = Some(msg),
                Some(Packet::Worker(msg) | Packet::Output(msg)) => self.send(msg)?,
                Some(Packet::End) => done = true,
                Some(Packet::Closed) => pipes -= 1,
                Some(Packet::Client(_)) => {}
                None if !done && !disconnected => {
                    let _ = write(&*socket, &json!({"command":"disconnect","type":"request"}));
                    disconnected = true;
                }
                None => break,
            }
            if done && pipes == 0 {
                break;
            }
        }
        if let Some(p) = &mut child {
            if !done {
                let _ = p.kill();
            }
            let _ = p.wait();
        }
        if let Some(msg) = exit {
            self.send(msg)?;
        }
        self.send(event("terminated", json!({})))?;
        Ok(())
    }
}

pub(crate) fn serve() -> io::Result<i32> {
    let (tx, rx) = mpsc::channel();
    let mut proxy = Proxy {
        seq: 0,
        tx: tx.clone(),
        rx,
    };
    thread::spawn(move || {
        let mut input = io::stdin().lock();
        while let Ok(packet) = read(&mut input) {
            if tx.send(Packet::Client(packet)).is_err() {
                return;
            }
        }
        let _ = tx.send(Packet::Client(
            json!({"type":"request","command":"disconnect"}),
        ));
    });
    let initialize = proxy.client()?;
    if initialize["command"] != "initialize" {
        return Err(io::Error::other("Expected initialize"));
    }
    proxy.send(response(&initialize, Ok(capabilities())))?;
    loop {
        let request = proxy.client()?;
        match request["command"].as_str() {
            Some("launch") => {
                if let Err(error) = proxy.launch(&initialize["arguments"], &request) {
                    proxy.send(response(&request, Err(error)))?;
                    proxy.send(event("terminated", json!({})))?;
                }
                return Ok(0);
            }
            Some("disconnect") => {
                proxy.send(response(&request, Ok(json!({}))))?;
                return Ok(0);
            }
            _ => proxy.send(response(&request, Err(io::Error::other("Expected launch"))))?,
        }
    }
}

pub(crate) fn worker(address: &str) -> io::Result<i32> {
    let key = std::env::var(KEY).map_err(|_| io::Error::other("Missing debug session"))?;
    let stream = Arc::new(Stream::connect(endpoint(address)?)?);
    write(&*stream, &json!({"key":key}))?;
    let hello = read(&mut BufReader::new(&*stream))?;
    let request = &hello["launch"];
    let connection = Adapter::new(stream.clone(), &hello["init"], request);
    let result = connection.launch();
    if let Err(error) = result {
        write(&*stream, &response(request, Err(error)))?;
        return Ok(1);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frames_use_byte_counts_and_leave_the_next_message_intact() {
        let mut bytes = Vec::new();
        for _ in 0..2 {
            write(&mut bytes, &json!({"v":"🦀"})).unwrap();
        }
        let mut input = bytes.as_slice();
        for _ in 0..2 {
            assert_eq!(read(&mut input).unwrap()["v"], "🦀");
        }
        for frame in [
            "Content-Length: 500000000\r\n\r\n",
            "Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
            "\r\n{}",
            "Content-Length: 2\r\n\r\n[",
        ] {
            assert!(read(&mut frame.as_bytes()).is_err());
        }
    }
}
