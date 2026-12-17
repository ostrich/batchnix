//! MORE stream input, line transformations, and terminal paging.

use std::io::{self, BufRead, BufReader, Write};

use super::options::is_switch_unless_existing_path;
use crate::io::Stream;
use crate::io::Streams;
use crate::io::file::input;
use crate::io::terminal::{key, page_height};
use crate::shell::{ExecutionResult, Shell};
use crate::syntax::ArgumentTail;

pub(super) fn run(
    shell: &mut Shell,
    arguments: Vec<String>,
    streams: &mut Streams,
) -> ExecutionResult {
    let request = parse(shell, arguments)?;
    page(shell, request, streams)?;
    shell.complete_with_status(0)
}

struct Request {
    files: Vec<Option<std::path::PathBuf>>,
    skip_first_lines: usize,
    squeeze_blank_lines: bool,
    clear_screen: bool,
    expand_form_feeds: bool,
    tab_width: usize,
}

fn parse(shell: &Shell, arguments: Vec<String>) -> io::Result<Request> {
    let mut files = Vec::new();
    let mut skip_first_lines = 0usize;
    let mut squeeze_blank_lines = false;
    let mut clear_screen = false;
    let mut expand_form_feeds = false;
    let mut tab_width = 8;
    let defaults = shell.env.get("MORE").map(String::as_str).unwrap_or("");
    for arg in super::compact::arguments(ArgumentTail::new(defaults), |word| {
        super::compact::group(word, super::compact::more)
    })
    .into_iter()
    .chain(arguments)
    {
        if arg.eq_ignore_ascii_case("/e") {
            continue;
        } else if arg.eq_ignore_ascii_case("/s") {
            squeeze_blank_lines = true;
        } else if arg.eq_ignore_ascii_case("/c") {
            clear_screen = true;
        } else if arg.eq_ignore_ascii_case("/p") {
            expand_form_feeds = true;
        } else if is_switch_unless_existing_path(&arg)
            && let Some(width) = arg.strip_prefix("/T").or_else(|| arg.strip_prefix("/t"))
        {
            tab_width = width
                .parse::<usize>()
                .ok()
                .filter(|value| (1..=32).contains(value))
                .ok_or_else(|| io::Error::other("Invalid MORE tab width"))?;
        } else if let Some(number) = arg.strip_prefix('+') {
            skip_first_lines = number
                .parse()
                .map_err(|_| io::Error::other("Invalid MORE line number"))?;
        } else if is_switch_unless_existing_path(&arg) {
            return Err(io::Error::other(format!("Unsupported MORE option {arg}")));
        } else {
            files.push(Some(shell.paths.resolve_path(&arg)?));
        }
    }
    Ok(Request {
        files,
        skip_first_lines,
        squeeze_blank_lines,
        clear_screen,
        expand_form_feeds,
        tab_width,
    })
}

fn page(shell: &Shell, request: Request, streams: &mut Streams) -> io::Result<()> {
    let Request {
        mut files,
        skip_first_lines,
        squeeze_blank_lines,
        clear_screen: clear_between_pages,
        expand_form_feeds,
        tab_width,
    } = request;
    let stdin = files.is_empty();
    if stdin {
        files.push(None);
    }
    let file_count = files.len();
    let pipe_input = stdin && !matches!(streams.stdin(), Stream::File(_));
    let paginate = Stream::Inherit(0).is_terminal() && streams.stdout().is_terminal();
    let page_height = if paginate {
        page_height(24)
    } else {
        usize::MAX
    };
    let mut line = Vec::new();
    let mut rendered = Vec::new();
    let mut final_line_terminated = false;
    'files: for (file_index, path) in files.into_iter().enumerate() {
        let (source, file_size) = match path {
            Some(path) => match std::fs::File::open(&path) {
                Ok(file) => {
                    let size = if paginate {
                        file.metadata().ok().map(|metadata| metadata.len())
                    } else {
                        None
                    };
                    (Stream::file(file), size)
                }
                Err(_) => {
                    return Err(io::Error::other(format!(
                        "Cannot access file {}",
                        shell.paths.display_path(&path)
                    )));
                }
            },
            None => (input(None, streams)?, None),
        };
        let skip = if file_index == 0 { skip_first_lines } else { 0 };
        let mut reader = BufReader::new(source);
        line.clear();
        let mut index = 0;
        let mut bytes_read = 0;
        let mut displayed = false;
        let mut page = PageState::new(page_height, skip);
        let mut form_feed_blank = false;
        loop {
            // Form-feed padding consumes a screen row without advancing the input
            // line number or counting toward the byte progress shown at the prompt.
            let padding = std::mem::take(&mut form_feed_blank);
            if padding {
                line.extend_from_slice(b"\r\n");
            } else if reader.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            let line_start = bytes_read;
            if !padding {
                bytes_read += line.len() as u64;
                index += 1;
                final_line_terminated = line.ends_with(b"\n");
            }
            let empty = line.iter().all(u8::is_ascii_whitespace);
            let action = page.next_line(paginate, squeeze_blank_lines, expand_form_feeds, empty);
            if action != LineAction::Skip {
                if action == LineAction::Prompt {
                    let percentage = file_size
                        .filter(|&size| size != 0)
                        .map(|size| (u128::from(line_start) * 100 / u128::from(size)).min(100));
                    let previous_line = index - usize::from(!padding);
                    match read_pager_action(streams, previous_line, page_height, percentage)? {
                        PagerAction::Quit => return Ok(()),
                        PagerAction::NextFile => continue 'files,
                        PagerAction::Display(count) => {
                            page.remaining = count;
                            if clear_between_pages && count == page_height {
                                rewind_page(streams)?;
                            }
                        }
                        PagerAction::Skip(count) => {
                            page.skip_from_prompt(count);
                            if clear_between_pages {
                                rewind_page(streams)?;
                            }
                            line.clear();
                            continue;
                        }
                    }
                }
                let output = streams.stdout_mut();
                displayed = true;
                let form_feed = if memchr::memchr2(b'\t', b'\x0c', &line).is_some() {
                    let form_feed = render_line(&line, &mut rendered, tab_width, expand_form_feeds);
                    output.write_all(&rendered)?;
                    form_feed
                } else {
                    output.write_all(&line)?;
                    false
                };
                if form_feed && paginate && !squeeze_blank_lines {
                    for _ in 1..page.remaining {
                        output.write_line_ending()?;
                    }
                    page.remaining = 1;
                    form_feed_blank = true;
                }
                page.remaining = page.remaining.saturating_sub(1);
            }
            line.clear();
        }
        if paginate && displayed && file_index + 1 < file_count {
            if matches!(
                read_pager_action(streams, index, page_height, file_size.map(|_| 100))?,
                PagerAction::Quit
            ) {
                return Ok(());
            }
            if clear_between_pages {
                rewind_page(streams)?;
            }
        }
    }
    if stdin && (pipe_input || !final_line_terminated) {
        streams.write_stdout_line("")?;
    }
    Ok(())
}

fn rewind_page(streams: &mut Streams) -> io::Result<()> {
    crossterm::execute!(streams.stdout_mut(), crossterm::cursor::MoveTo(0, 0))
}

fn render_line(input: &[u8], output: &mut Vec<u8>, width: usize, expand_form_feeds: bool) -> bool {
    output.clear();
    let mut column = 0;
    for &byte in input {
        match byte {
            b'\t' => {
                let spaces = width - column % width;
                output.extend(std::iter::repeat_n(b' ', spaces));
                column += spaces;
            }
            b'\x0c' => {
                output.extend_from_slice(b"\r\n");
                if expand_form_feeds {
                    return true;
                }
                column = 0;
            }
            b'\r' | b'\n' => {
                output.push(byte);
                column = 0;
            }
            _ => {
                output.push(byte);
                column += 1;
            }
        }
    }
    false
}

#[derive(PartialEq, Eq)]
enum LineAction {
    Skip,
    Display,
    Prompt,
}

struct PageState {
    height: usize,
    remaining: usize,
    skip: usize,
    previous_blank: bool,
}

impl PageState {
    fn new(height: usize, skip: usize) -> Self {
        Self {
            height,
            remaining: height,
            skip,
            previous_blank: false,
        }
    }

    fn next_line(
        &mut self,
        paginate: bool,
        squeeze_blanks: bool,
        expand_form_feeds: bool,
        blank: bool,
    ) -> LineAction {
        let consecutive_blank = self.previous_blank && blank;
        self.previous_blank = blank;
        if self.skip != 0 {
            self.skip -= 1;
            LineAction::Skip
        } else if paginate && self.remaining == 0 {
            LineAction::Prompt
        } else if squeeze_blanks && consecutive_blank {
            if expand_form_feeds {
                self.remaining = self.remaining.saturating_sub(1);
            }
            LineAction::Skip
        } else {
            LineAction::Display
        }
    }

    fn skip_from_prompt(&mut self, count: usize) {
        // The current line has already been read and is part of the skip.
        self.skip = count.saturating_sub(1);
        self.remaining = self.height;
    }
}

enum PromptLabel {
    Progress,
    LineNumber,
}

enum PagerAction {
    Quit,
    NextFile,
    Display(usize),
    Skip(usize),
}

fn read_pager_action(
    streams: &mut Streams,
    index: usize,
    page_height: usize,
    percentage: Option<u128>,
) -> io::Result<PagerAction> {
    let mut label = PromptLabel::Progress;
    // Read pager keys from the console. The command's stdin may be the pipe
    // whose bytes are being paged.
    let mut console = Streams::default();
    let progress = percentage
        .map(|percentage| format!("({percentage}%)"))
        .unwrap_or_default();
    loop {
        let prompt = if matches!(label, PromptLabel::LineNumber) {
            format!("-- More {progress}[Line: {index}] --")
        } else {
            format!("-- More {progress} --")
        };
        write!(streams.stdout_mut(), "{prompt} ")?;
        streams.stdout_mut().flush()?;
        let action = match key(&mut console, None)? {
            Some('q' | 'Q' | '\x03') | None => PagerAction::Quit,
            Some('f' | 'F') => PagerAction::NextFile,
            Some(' ') => PagerAction::Display(page_height),
            Some('\n') => PagerAction::Display(1),
            Some('=') => {
                label = PromptLabel::LineNumber;
                streams.stdout_mut().write_all(b"\r")?;
                continue;
            }
            Some('?') => {
                streams.write_stdout_line("\nSpace: next page  Enter: next line  F: next file  Q: quit\n=: line number  P: display lines  S: skip lines")?;
                continue;
            }
            Some(ch @ ('p' | 'P' | 's' | 'S')) => {
                let Some(count) = read_line_count(streams, &mut console, &prompt)? else {
                    continue;
                };
                if ch.eq_ignore_ascii_case(&'p') {
                    PagerAction::Display(count)
                } else {
                    PagerAction::Skip(count)
                }
            }
            _ => continue,
        };
        streams.stdout_mut().write_all(b"\r")?;
        crossterm::execute!(
            streams.stdout_mut(),
            crossterm::terminal::Clear(crossterm::terminal::ClearType::UntilNewLine)
        )?;
        return Ok(action);
    }
}

fn read_line_count(
    streams: &mut Streams,
    console: &mut Streams,
    prompt: &str,
) -> io::Result<Option<usize>> {
    write!(streams.stdout_mut(), "\r{prompt} Lines: ")?;
    streams.stdout_mut().flush()?;
    let mut digits = String::new();
    loop {
        match key(console, None)? {
            Some(ch) if ch.is_ascii_digit() && digits.len() < 20 => {
                digits.push(ch);
                write!(streams.stdout_mut(), "{ch}")?;
                streams.stdout_mut().flush()?;
            }
            Some('\x08') if digits.pop().is_some() => {
                streams.stdout_mut().write_all(b"\x08 \x08")?;
                streams.stdout_mut().flush()?;
            }
            Some('\n') => return Ok(digits.parse().ok().filter(|&count| count > 0)),
            Some('\x03' | '\x1b') | None => return Ok(None),
            _ => {}
        }
    }
}
