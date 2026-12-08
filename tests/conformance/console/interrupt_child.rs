//! A foreground process that waits for the terminal interrupt in the smoke test.
use std::io::{self, Write};
use std::time::Duration;

fn main() -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "interrupt-ready")?;
    output.flush()?;
    std::thread::sleep(Duration::from_secs(20));
    Ok(())
}
