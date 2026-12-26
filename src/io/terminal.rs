//! Shared terminal input, display operations, and confirmation prompts.

use std::{
    io::{self, Read, Write},
    time::{Duration, Instant},
};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};

use crate::io::{Stream, Streams};

pub fn key(streams: &mut Streams, wait: Option<Duration>) -> io::Result<Option<char>> {
    if !streams.stdin().is_terminal() {
        let mut byte = [0];
        return Ok((streams.stdin_mut().read(&mut byte)? != 0).then(|| char::from(byte[0])));
    }
    // A stopped pipeline peer may have the debugger prompt open. Wait
    // for it to relinquish console input before switching to raw mode.
    let _input = io::stdin().lock();
    let raw_mode = RawMode::enter()?;
    let result = terminal_key(wait);
    raw_mode.restore()?;
    result
}

pub(crate) fn clear_screen(output: &mut impl Write) -> io::Result<()> {
    crossterm::execute!(
        output,
        crossterm::terminal::Clear(crossterm::terminal::ClearType::All),
        crossterm::cursor::MoveTo(0, 0)
    )
}

pub(crate) fn output_width(output: &Stream) -> Option<usize> {
    // An internal redirection can leave the process attached to a terminal.
    // Only use its dimensions when the command actually writes there.
    if !output.is_terminal() {
        return None;
    }
    let (columns, _) = crossterm::terminal::size().ok()?;
    (columns > 0).then_some(usize::from(columns))
}

pub(crate) fn page_height(fallback_rows: usize) -> usize {
    crossterm::terminal::size().map_or(fallback_rows, |(_, rows)| {
        usize::from(rows.saturating_sub(1).max(1))
    })
}

pub(crate) fn with_dos_colors(
    output: &mut Stream,
    attributes: Option<u8>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let Some(attributes) = attributes else {
        return write(output);
    };
    #[cfg(windows)]
    {
        let Stream::Inherit(stream) = *output else {
            return write(output);
        };
        crate::platform::console::with_text_attributes(stream, output, attributes, write)
    }
    #[cfg(not(windows))]
    write_ansi_colors(output, attributes, write)
}

#[cfg(not(windows))]
fn write_ansi_colors(
    output: &mut impl Write,
    attributes: u8,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    use crossterm::style::ResetColor;
    set_colors(output, Some(attributes))?;
    let result = write(output);
    let reset = crossterm::execute!(output, ResetColor);
    result.and(reset)
}

struct RawMode {
    restore_on_drop: bool,
}

impl RawMode {
    fn enter() -> io::Result<Self> {
        crossterm::terminal::enable_raw_mode()?;
        Ok(Self {
            restore_on_drop: true,
        })
    }

    fn restore(mut self) -> io::Result<()> {
        self.restore_on_drop = false;
        crossterm::terminal::disable_raw_mode()
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        if self.restore_on_drop {
            let _ = crossterm::terminal::disable_raw_mode();
        }
    }
}

fn terminal_key(wait: Option<Duration>) -> io::Result<Option<char>> {
    let started = Instant::now();
    loop {
        // Keep one deadline while skipping non-key events, including key-release
        // notifications, so they cannot extend the timeout.
        if let Some(wait) = wait {
            let remaining = wait.saturating_sub(started.elapsed());
            if remaining.is_zero() || !event::poll(remaining)? {
                return Ok(None);
            }
        }
        if let Event::Key(event) = event::read()?
            && event.kind != KeyEventKind::Release
        {
            match event.code {
                KeyCode::Char('c' | 'C') if event.modifiers.contains(KeyModifiers::CONTROL) => {
                    return Ok(Some('\x03'));
                }
                KeyCode::Char(ch) => return Ok(Some(ch)),
                KeyCode::Enter => return Ok(Some('\n')),
                KeyCode::Backspace => return Ok(Some('\x08')),
                KeyCode::Esc => return Ok(Some('\x1b')),
                _ => {}
            }
        }
    }
}
pub(crate) fn confirm(streams: &mut Streams, prompt: &str) -> io::Result<bool> {
    Ok(matches!(
        prompt_answer(streams, prompt)?.as_str(),
        "y" | "yes"
    ))
}

pub(crate) enum OverwritePolicy {
    Ask,
    All,
}

impl OverwritePolicy {
    pub(crate) fn new(overwrite: bool) -> Self {
        if overwrite { Self::All } else { Self::Ask }
    }

    pub(crate) fn allows(
        &mut self,
        streams: &mut Streams,
        prompt: impl FnOnce() -> String,
    ) -> io::Result<bool> {
        if matches!(self, Self::All) {
            return Ok(true);
        }
        Ok(match prompt_answer(streams, &prompt())?.as_str() {
            "y" | "yes" => true,
            "a" | "all" => {
                *self = Self::All;
                true
            }
            _ => false,
        })
    }
}

fn prompt_answer(streams: &mut Streams, prompt: &str) -> io::Result<String> {
    streams.stdout_mut().write_all(prompt.as_bytes())?;
    streams.stdout_mut().flush()?;
    let answer = streams.read_line()?.unwrap_or_default();
    let answer = answer.trim_end_matches(['\r', '\n']);
    if !streams.stdin().is_terminal() {
        streams.write_stdout_line(answer)?;
    }
    Ok(answer.trim().to_ascii_lowercase())
}

pub(crate) fn set_title(output: &mut impl Write, title: String) -> io::Result<()> {
    crossterm::execute!(output, crossterm::terminal::SetTitle(title))
}

pub(crate) fn set_colors(output: &mut impl Write, attributes: Option<u8>) -> io::Result<()> {
    let Some(attributes) = attributes else {
        return crossterm::execute!(output, crossterm::style::ResetColor);
    };
    use crossterm::style::{Color, SetBackgroundColor, SetForegroundColor};
    const COLORS: [Color; 16] = [
        Color::Black,
        Color::DarkBlue,
        Color::DarkGreen,
        Color::DarkCyan,
        Color::DarkRed,
        Color::DarkMagenta,
        Color::DarkYellow,
        Color::Grey,
        Color::DarkGrey,
        Color::Blue,
        Color::Green,
        Color::Cyan,
        Color::Red,
        Color::Magenta,
        Color::Yellow,
        Color::White,
    ];
    crossterm::execute!(
        output,
        SetForegroundColor(COLORS[usize::from(attributes & 15)]),
        SetBackgroundColor(COLORS[usize::from(attributes >> 4)])
    )
}
