//! Command-line startup and input mode selection.

mod completion;
mod config;
mod interactive;

use crate::io::Streams;
use crate::shell::{ControlFlow, Shell};
use crate::syntax::{self, CmdSwitch, CommandMode};

pub(crate) use interactive::repl;
use std::io;

pub fn run_cli() -> i32 {
    match run_with_arguments(
        std::env::args_os()
            .skip(1)
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect(),
    ) {
        Ok(status) => status,
        Err(error) => {
            eprintln!("batchnix: {error}");
            1
        }
    }
}

fn print_usage() {
    const USAGE: &str = "Usage: batchnix [OPTIONS] [FILE [ARGS...] | /C COMMAND | /K COMMAND]

  -h, --help, /?             Print this help
  -v, --version              Print the version
  -d, --drive C=/path        Map a drive on Linux or macOS (repeatable)
  -e, --encoding LABEL       Set the batch script encoding
  -x, --exe NAME.exe=PROGRAM Map a native executable on Linux or macOS (repeatable)
  -c, --config FILE          Use only this configuration file
  -n, --no-config            Skip configuration files
  --trace                    Trace script execution to standard error
  /E:ON | /E:OFF             Enable or disable command extensions
  /V:ON | /V:OFF             Enable or disable delayed expansion
  /F:ON | /F:OFF             Enable or disable interactive filename completion
  /T:bf                      Set terminal background and foreground colors in hex
  /Q                         Start with command echoing off
  /A                         Write redirected shell text using the active code page
  /U                         Write redirected shell text as UTF-16LE
  /S                         Strip outer command quotes for /C or /K
  /D                         Skip interactive startup scripts";
    println!("{USAGE}");
    #[cfg(unix)]
    println!("\nSee man batchnix for configuration and examples.");
}

fn run_with_arguments(args: Vec<String>) -> io::Result<i32> {
    if let Some(first) = args.first() {
        match first.to_ascii_lowercase().as_str() {
            "-h" | "--help" | "/?" => {
                print_usage();
                return Ok(0);
            }
            "-v" | "--version" => {
                println!("batchnix {}", env!("CARGO_PKG_VERSION"));
                return Ok(0);
            }
            _ => {}
        }
    }
    let mut shell = Shell::new()?;
    #[cfg(windows)]
    {
        shell.command_line = crate::platform::process::command_line().map(Into::into);
    }
    #[cfg(not(windows))]
    {
        let program = std::env::args_os().next().unwrap_or_default();
        shell.command_line = Some(
            std::iter::once(quote_argument(&program.to_string_lossy()))
                .chain(args.iter().map(|argument| quote_argument(argument)))
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
        );
    }
    let mut streams = Streams::default();
    let mut index = 0;
    let mut quotes = syntax::CommandQuotes::Argument;
    let mut config = config::Options::default();
    let mut skip_startup = false;
    let mut command_mode = None;
    'options: while let Some(arg) = args.get(index) {
        if let Some(switches) = CmdSwitch::startup(arg)
            && !(cfg!(unix) && switches.len() > 1 && std::path::Path::new(arg).exists())
        {
            for switch in switches {
                if let CmdSwitch::Command(mode) = switch {
                    command_mode = Some(mode);
                    break 'options;
                }
                if matches!(switch, CmdSwitch::DisableAutoRun) {
                    skip_startup = true;
                }
                if matches!(switch, CmdSwitch::StripCommandQuotes) {
                    quotes = syntax::CommandQuotes::Strip;
                }
                shell.apply_cmd_switch(switch, &mut streams)?;
            }
            index += 1;
            continue;
        }
        match arg.to_ascii_lowercase().as_str() {
            "-h" | "--help" | "/?" => {
                print_usage();
                return Ok(0);
            }
            "-v" | "--version" => {
                println!("batchnix {}", env!("CARGO_PKG_VERSION"));
                return Ok(0);
            }
            #[cfg(unix)]
            "-x" | "--exe" => {
                index += 1;
                config.overrides.push(
                    args.get(index)
                        .ok_or_else(|| io::Error::other("Missing executable mapping"))?,
                );
            }
            "-c" | "--config" => {
                index += 1;
                config.file = Some(
                    args.get(index)
                        .ok_or_else(|| io::Error::other("Missing configuration file"))?,
                );
            }
            "--trace" => shell.tracing = true,
            "-n" | "--no-config" => config.disabled = true,
            #[cfg(windows)]
            "-x" | "--exe" => {
                return Err(io::Error::other(
                    "Executable mappings require Linux or macOS",
                ));
            }
            "-d" | "--drive" => {
                index += 1;
                shell.paths.map_drive(
                    args.get(index)
                        .ok_or_else(|| io::Error::other("Missing drive mapping"))?,
                )?;
            }
            "-e" | "--encoding" => {
                index += 1;
                let encoding = args
                    .get(index)
                    .filter(|name| encoding_rs::Encoding::for_label(name.as_bytes()).is_some())
                    .ok_or_else(|| io::Error::other("Unknown script encoding"))?;
                shell
                    .env
                    .insert("BATCHNIX_ENCODING".into(), encoding.clone());
            }
            _ => break,
        }
        index += 1;
    }
    let config = config.load()?;
    #[cfg(unix)]
    {
        shell.executable_mappings = config.mappings.into();
    }
    // Only the top-level CLI initializes the prompt. Run before /K so its
    // command sees the startup environment, even if it exits immediately.
    let opens_prompt = command_mode == Some(CommandMode::KeepOpen) || index == args.len();
    if opens_prompt && !skip_startup && interactive::has_terminal(&streams) {
        for path in config.startup {
            let arg0 = quote_argument(&path.to_string_lossy());
            match shell.execute_batch_script(&path, &arg0, "", &mut streams) {
                Ok(ControlFlow::ExitShell) => return Ok(shell.command_status()),
                Ok(_) => {}
                Err(error) => streams
                    .write_stderr_line(&format!("batchnix: startup {}: {error}", path.display()))?,
            }
        }
    }
    if let Some(mode) = command_mode {
        let command = args[index + 1..].join(" ");
        return shell.execute_cmd_command(mode, &command, quotes, &mut streams);
    }
    if let Some(arg) = args.get(index) {
        let path = shell.paths.resolve_path(arg)?;
        let arg0 = quote_argument(arg);
        let argument_tail = args[index + 1..]
            .iter()
            .map(|arg| quote_argument(arg))
            .collect::<Vec<_>>()
            .join(" ");
        shell.execute_batch_script(&path, &arg0, &argument_tail, &mut streams)?;
        return Ok(shell.command_status());
    }
    repl(&mut shell, &mut streams, false)?;
    Ok(shell.command_status())
}

fn quote_argument(arg: &str) -> String {
    if arg.is_empty() || arg.contains(|ch: char| syntax::is_batch_delimiter(ch) || ch == '^') {
        format!("\"{arg}\"")
    } else {
        arg.into()
    }
}
