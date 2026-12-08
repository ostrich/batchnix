//! Deterministic native child for argument, environment, and pipe observations.

use std::{
    env, fs,
    io::{self, Read, Write},
    path::PathBuf,
    process::ExitCode,
};

fn main() -> io::Result<ExitCode> {
    let mut arguments = env::args().skip(1);
    let operation = arguments.next();
    match operation.as_deref() {
        Some("launch") => {
            let name = arguments.next().unwrap();
            // A temporary directory may be reached through /var or /private/var
            // on macOS. Compare the actual directories when computing the path.
            let root = fs::canonicalize(PathBuf::from(env::var_os("TORTURE_ROOT").unwrap()))?;
            let cwd = fs::canonicalize(env::current_dir()?)?;
            let relative = cwd.strip_prefix(&root).map_err(io::Error::other)?;
            let directory = relative.to_string_lossy().replace('\\', "/");
            let scope = env::var("TORTURE_SCOPE").unwrap();
            let arguments: Vec<_> = arguments.collect();
            fs::write(
                root.join("audit work").join(format!("{name}.txt")),
                format!("cwd=[{directory}]\r\nscope=[{scope}]\r\nargv={arguments:?}\r\n"),
            )?;
        }
        Some("noise") => {
            io::stdout().write_all(b"native stdout\r\n")?;
            io::stdout().flush()?;
            io::stderr().write_all(b"native stderr\r\n")?;
        }
        Some("stream") => {
            let mut input = io::stdin().lock();
            let mut prefix = [0; 128];
            let bytes = if arguments.next().as_deref() == Some("early-consumer") {
                input.read_exact(&mut prefix)?;
                prefix.len() as u64
            } else {
                io::copy(&mut input, &mut io::sink())?
            };
            write!(io::stdout(), "bytes={bytes}\r\n")?;
        }
        Some("verify") if env::var("TORTURE_MODE").as_deref() == Ok("helper-failure") => {
            return Ok(ExitCode::from(23));
        }
        Some("verify") => {}
        _ => return Err(io::Error::other("Unknown audit helper operation")),
    }
    Ok(ExitCode::SUCCESS)
}
