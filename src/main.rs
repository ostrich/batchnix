fn main() -> std::process::ExitCode {
    let status = batchnix::run_cli();
    #[cfg(windows)]
    std::process::exit(status);
    #[cfg(not(windows))]
    std::process::ExitCode::from(status as u8)
}
