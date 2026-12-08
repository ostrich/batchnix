//! Local child process for the compound batch stress workflow.
use std::fs::OpenOptions;
use std::io::{self, Read, Write};

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some(kind @ ("record" | "bridge")) => {
            let mut log = OpenOptions::new()
                .create(true)
                .append(true)
                .open("work/arguments.txt")?;
            write!(log, "{kind}:")?;
            for arg in args {
                write!(log, "[{arg}]")?;
            }
            log.write_all(b"\r\n")?;
            if kind == "bridge" && std::env::var("STRESS_FAIL").as_deref() == Ok("1") {
                std::process::exit(23);
            }
        }
        Some("noise") => {
            io::stdout().write_all(b"child stdout\r\n")?;
            io::stdout().flush()?;
            io::stderr().write_all(b"child stderr\r\n")?;
        }
        Some("stream") => {
            let mut input = io::stdin().lock();
            let mut buffer = [0; 8192];
            let early = args.next().as_deref() == Some("early");
            let (bytes, lines) = if early {
                input.read_exact(&mut buffer[..128])?;
                (
                    128,
                    buffer[..128].iter().filter(|&&byte| byte == b'\n').count(),
                )
            } else {
                let mut bytes = 0;
                let mut lines = 0;
                loop {
                    let read = input.read(&mut buffer)?;
                    if read == 0 {
                        break;
                    }
                    bytes += read;
                    lines += buffer[..read].iter().filter(|&&byte| byte == b'\n').count();
                }
                (bytes, lines)
            };
            write!(io::stdout(), "bytes={bytes} lines={lines}\r\n")?;
        }
        _ => {
            return Err(io::Error::other(
                "Missing or unknown stress fixture operation",
            ));
        }
    }
    Ok(())
}
