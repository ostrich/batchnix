use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

fn wait_for(path: &str) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !Path::new(path).is_file() {
        if Instant::now() >= deadline {
            return Err(io::Error::other(format!("Timed out waiting for {path}")));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args = env::args().skip(1);
    match args.next().as_deref() {
        Some("inspect") => {
            println!("cwd={}", env::current_dir()?.file_name().unwrap().display());
            println!("marker={}", env::var("START_MARKER").unwrap_or_default());
            for argument in args {
                println!("arg=[{argument}]");
            }
        }
        Some("env") => println!("marker={}", env::var("START_MARKER").unwrap_or_default()),
        Some("exit") => std::process::exit(args.next().unwrap().parse().unwrap()),
        Some("worker") => {
            wait_for("go.txt")?;
            fs::write("done.txt", b"child finished")?;
        }
        Some("release") => {
            if Path::new("done.txt").exists() {
                return Err(io::Error::other(
                    "The asynchronous child finished too early",
                ));
            }
            fs::write("go.txt", b"parent resumed")?;
            wait_for("done.txt")?;
            println!("child completed after parent resumed");
        }
        Some("record") => fs::write(args.next().unwrap(), args.next().unwrap())?,
        Some("await") => wait_for(&args.next().unwrap())?,
        _ => return Err(io::Error::other("Unknown START fixture command")),
    }
    Ok(())
}
