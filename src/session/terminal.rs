//! A terminal in a tab: a program (`ssh`, or any console program) in a pseudo-terminal (on
//! Windows ConPTY, on macOS a Unix pty), its output parsed into a screen grid by `alacritty_terminal`.
//! A thread of ours moves bytes between the program and the grid and wakes the interface only
//! when something changed; when the program ends it keeps reading until the output stops, so
//! the last lines (an SSH error, «Connection closed») are not lost. Drawing and keys are not
//! here: see `terminal_view` and `terminal_keys`.
//!
//! This module declares `unsafe`: registering the pipes with the poller, and asking Windows
//! which character a key gives with AltGr.
#![allow(unsafe_code)]

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener, OnResize, WindowSize};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::tty::{self, ChildEvent, EventedPty, EventedReadWrite, Options, Shell};
use alacritty_terminal::vte::ansi::Processor;
use eframe::egui::Key;
use polling::{Event, Events, PollMode, Poller};

use super::palette;

/// Lines kept above the screen for scrolling back.
const HISTORY: usize = 10_000;
/// After the program ends: the output is complete once nothing arrived for this long…
const DRAIN_QUIET: Duration = Duration::from_millis(200);
/// …or at the latest after this.
const DRAIN_MAX: Duration = Duration::from_secs(2);

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// The program to run and what it finds in its environment (a profile's name or a one-time
/// token, never a password: see `askpass`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalJob {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// Size of the screen in cells, and of a cell in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridSize {
    pub columns: u16,
    pub lines: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl GridSize {
    pub const DEFAULT: Self = Self {
        columns: 80,
        lines: 24,
        cell_width: 8,
        cell_height: 16,
    };

    fn window(self) -> WindowSize {
        WindowSize {
            num_cols: self.columns,
            num_lines: self.lines,
            cell_width: self.cell_width,
            cell_height: self.cell_height,
        }
    }

    fn cells(self) -> TermSize {
        TermSize::new(usize::from(self.columns), usize::from(self.lines))
    }
}

/// How the program ended. `code` is `None` when Windows did not say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
}

enum Msg {
    Input(Vec<u8>),
    Resize(WindowSize),
    Shutdown,
}

/// Where typed bytes go: the program, or memory for a terminal without one (tests).
#[derive(Clone)]
enum Input {
    Program {
        sender: Sender<Msg>,
        poller: Arc<Poller>,
    },
    Memory(Arc<Mutex<Vec<u8>>>),
}

impl Input {
    fn send(&self, msg: Msg) {
        match self {
            Self::Program { sender, poller } => {
                if sender.send(msg).is_ok() {
                    let _ = poller.notify();
                }
            }
            Self::Memory(written) => {
                if let Msg::Input(bytes) = msg {
                    lock(written).extend(bytes);
                }
            }
        }
    }
}

struct Shared {
    exit: Option<Exit>,
    size: GridSize,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A thread that panicked leaves plain data behind: keep using it.
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Hears the grid while it parses: answers the program's questions (cursor position, colors,
/// size). Clipboard requests (OSC 52) are ignored: a remote host neither reads nor fills the
/// Windows clipboard.
#[derive(Clone)]
pub struct Listener {
    input: Input,
    shared: Arc<Mutex<Shared>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => self.input.send(Msg::Input(text.into_bytes())),
            TermEvent::ColorRequest(index, format) => {
                let color = palette::reported(index, &Default::default());
                self.input.send(Msg::Input(format(color).into_bytes()));
            }
            TermEvent::TextAreaSizeRequest(format) => {
                let size = lock(&self.shared).size;
                self.input
                    .send(Msg::Input(format(size.window()).into_bytes()));
            }
            _ => {}
        }
    }
}

pub type Grid = Term<Listener>;

/// One terminal. Dropping it ends the program (the pseudo-console closes).
pub struct Terminal {
    term: Arc<FairMutex<Grid>>,
    input: Input,
    shared: Arc<Mutex<Shared>>,
}

impl Terminal {
    /// Starts the program in a pseudo-console of `size`. `waker` is called from the terminal's
    /// thread whenever the screen changed or the program ended.
    pub fn start(job: &TerminalJob, size: GridSize, waker: Option<Waker>) -> std::io::Result<Self> {
        let poller = Arc::new(Poller::new()?);
        let (sender, receiver) = channel();
        let input = Input::Program {
            sender,
            poller: poller.clone(),
        };
        let terminal = Self::with_input(input, size);
        let options = Options {
            shell: Some(Shell::new(
                job.program.to_string_lossy().into_owned(),
                job.args.clone(),
            )),
            working_directory: None,
            drain_on_exit: false,
            env: job.env.iter().cloned().collect::<HashMap<_, _>>(),
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, size.window(), 0)?;
        let pump = Pump {
            pty,
            poller,
            receiver,
            term: terminal.term.clone(),
            shared: terminal.shared.clone(),
            waker,
        };
        std::thread::Builder::new()
            .name("terminal".into())
            .spawn(move || pump.run())?;
        Ok(terminal)
    }

    /// A terminal without a program: what is typed is kept, output is fed by hand. For tests
    /// and for launchers that do not start anything.
    pub fn detached(size: GridSize) -> Self {
        Self::with_input(Input::Memory(Arc::default()), size)
    }

    fn with_input(input: Input, size: GridSize) -> Self {
        let shared = Arc::new(Mutex::new(Shared { exit: None, size }));
        let listener = Listener {
            input: input.clone(),
            shared: shared.clone(),
        };
        let config = Config {
            scrolling_history: HISTORY,
            ..Config::default()
        };
        let term = Term::new(config, &size.cells(), listener);
        Self {
            term: Arc::new(FairMutex::new(term)),
            input,
            shared,
        }
    }

    /// Sends typed or pasted bytes to the program.
    pub fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.input.send(Msg::Input(bytes));
        }
    }

    /// The screen grid, locked: hold it only while drawing or changing it.
    pub fn grid(&self) -> impl std::ops::DerefMut<Target = Grid> + '_ {
        self.term.lock()
    }

    pub fn size(&self) -> GridSize {
        lock(&self.shared).size
    }

    /// Follows the size of the tab: the grid and the program see the new size.
    pub fn resize(&self, size: GridSize) {
        let mut shared = lock(&self.shared);
        if shared.size == size {
            return;
        }
        shared.size = size;
        drop(shared);
        self.term.lock().resize(size.cells());
        self.input.send(Msg::Resize(size.window()));
    }

    /// `Some` once the program has ended and its last output is on the screen.
    pub fn exit(&self) -> Option<Exit> {
        lock(&self.shared).exit
    }

    /// Bytes written to a detached terminal so far.
    pub fn written(&self) -> Vec<u8> {
        match &self.input {
            Input::Memory(written) => lock(written).clone(),
            Input::Program { .. } => Vec::new(),
        }
    }

    /// Output for a detached terminal, as if the program had printed it.
    pub fn feed(&self, bytes: &[u8]) {
        let mut parser: Processor = Processor::new();
        parser.advance(&mut *self.term.lock(), bytes);
    }

    /// Ends a detached terminal, as if its program had exited with `code`.
    pub fn finish(&self, code: Option<i32>) {
        lock(&self.shared).exit = Some(Exit { code });
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.input.send(Msg::Shutdown);
    }
}

/// The terminal's thread: program output into the grid, typed bytes and size to the program.
struct Pump {
    pty: tty::Pty,
    poller: Arc<Poller>,
    receiver: Receiver<Msg>,
    term: Arc<FairMutex<Grid>>,
    shared: Arc<Mutex<Shared>>,
    waker: Option<Waker>,
}

impl Pump {
    fn wake(&self) {
        if let Some(wake) = &self.waker {
            wake();
        }
    }

    fn run(mut self) {
        let mut interest = Event::readable(0);
        // SAFETY: the pipes stay registered only while `self.pty` lives: they are deregistered
        // below, before `self.pty` is dropped at the end of this function, on every path out
        // of the loop (`run` has no early return after this point).
        let registered = unsafe { self.pty.register(&self.poller, interest, PollMode::Level) };
        let exit = if registered.is_ok() {
            self.pump(&mut interest)
        } else {
            Some(Exit { code: None })
        };
        let _ = self.pty.deregister(&self.poller);
        if let Some(exit) = exit {
            lock(&self.shared).exit = Some(exit);
        }
        self.wake();
        // Dropping the pseudo-console here ends the program if it still runs.
    }

    /// Runs until the program has ended and its output stopped (`Some`), or until the terminal
    /// is closed (`None`).
    fn pump(&mut self, interest: &mut Event) -> Option<Exit> {
        let mut parser: Processor = Processor::new();
        let mut buffer = vec![0u8; 64 * 1024];
        let mut pending: Vec<u8> = Vec::new();
        let mut events = Events::new();
        // When the program ended, and when output last arrived after that.
        let mut ended: Option<(Exit, Instant)> = None;
        let mut last_output = Instant::now();
        loop {
            let timeout = match ended {
                Some(_) => Some(DRAIN_QUIET),
                None => parser
                    .sync_timeout()
                    .sync_timeout()
                    .map(|at| at.saturating_duration_since(Instant::now())),
            };
            events.clear();
            if let Err(error) = self.poller.wait(&mut events, timeout)
                && error.kind() != ErrorKind::Interrupted
            {
                return Some(Exit { code: None });
            }

            for msg in self.receiver.try_iter() {
                match msg {
                    Msg::Input(bytes) => pending.extend(bytes),
                    Msg::Resize(size) => self.pty.on_resize(size),
                    Msg::Shutdown => return None,
                }
            }

            let read = self.read(&mut parser, &mut buffer);
            if read > 0 {
                last_output = Instant::now();
                self.wake();
            } else if ended.is_none()
                && parser
                    .sync_timeout()
                    .sync_timeout()
                    .is_some_and(|at| at <= Instant::now())
            {
                // A synchronized update that never finished: show what there is.
                parser.stop_sync(&mut *self.term.lock());
                self.wake();
            }

            if !pending.is_empty() {
                match self.pty.writer().write(&pending) {
                    Ok(written) => {
                        pending.drain(..written);
                    }
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                    Err(_) => pending.clear(),
                }
            }

            if ended.is_none()
                && let Some(ChildEvent::Exited(status)) = self.pty.next_child_event()
            {
                let exit = Exit {
                    code: status.and_then(|s| s.code()),
                };
                ended = Some((exit, Instant::now()));
            }
            if let Some((exit, since)) = ended {
                let quiet = last_output.max(since).elapsed() >= DRAIN_QUIET;
                if quiet || since.elapsed() >= DRAIN_MAX {
                    return Some(exit);
                }
            }

            let wants_write = !pending.is_empty();
            if wants_write != interest.writable {
                interest.writable = wants_write;
                let _ = self
                    .pty
                    .reregister(&self.poller, *interest, PollMode::Level);
            }
        }
    }

    /// Parses everything the program has printed so far; returns how many bytes.
    fn read(&mut self, parser: &mut Processor, buffer: &mut [u8]) -> usize {
        let mut total = 0;
        loop {
            let got = match self.pty.reader().read(buffer) {
                Ok(got) => got,
                Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                Err(_) => 0,
            };
            if got == 0 {
                return total;
            }
            parser.advance(&mut *self.term.lock(), &buffer[..got]);
            total += got;
        }
    }
}

/// The character a key gives with AltGr in the active keyboard layout (`@` for AltGr+ò on the
/// Italian keyboard). egui drops that text because Windows reports AltGr as Ctrl+Alt.
#[cfg(windows)]
pub fn altgr_text(physical: Key, shift: bool) -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MAPVK_VSC_TO_VK_EX, MapVirtualKeyExW, ToUnicodeEx, VK_CONTROL,
        VK_LCONTROL, VK_LMENU, VK_MENU, VK_RMENU, VK_SHIFT,
    };
    let scancode = scancode(physical)?;
    let mut state = [0u8; 256];
    for vk in [VK_CONTROL, VK_LCONTROL, VK_MENU, VK_LMENU, VK_RMENU] {
        state[usize::from(vk.0)] = 0x80;
    }
    if shift {
        state[usize::from(VK_SHIFT.0)] = 0x80;
    }
    let mut buffer = [0u16; 8];
    // SAFETY: plain Win32 calls on the interface thread; `state` and `buffer` are valid for
    // the whole call. Flag 4: the keyboard state is not changed (no dead key left pending).
    let written = unsafe {
        let layout = GetKeyboardLayout(0);
        let vk = MapVirtualKeyExW(scancode, MAPVK_VSC_TO_VK_EX, Some(layout));
        ToUnicodeEx(vk, scancode, &state, &mut buffer, 4, Some(layout))
    };
    let written = usize::try_from(written).ok().filter(|n| *n > 0)?;
    let text = String::from_utf16_lossy(&buffer[..written.min(buffer.len())]);
    text.chars().all(|c| !c.is_control()).then_some(text)
}

/// On macOS egui already gives the text of Option combinations: nothing to look up.
#[cfg(not(windows))]
pub fn altgr_text(_physical: Key, _shift: bool) -> Option<String> {
    None
}

/// Scan code (set 1) of the key at this position of a US keyboard, as egui names it.
#[cfg(windows)]
fn scancode(key: Key) -> Option<u32> {
    use Key::*;
    let rows: [(&[Key], u32); 4] = [
        (
            &[
                Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9, Num0, Minus, Equals,
            ],
            0x02,
        ),
        (
            &[Q, W, E, R, T, Y, U, I, O, P, OpenBracket, CloseBracket],
            0x10,
        ),
        (
            &[A, S, D, F, G, H, J, K, L, Semicolon, Quote, Backtick],
            0x1E,
        ),
        (
            &[Backslash, Z, X, C, V, B, N, M, Comma, Period, Slash],
            0x2B,
        ),
    ];
    rows.iter().find_map(|(keys, first)| {
        keys.iter()
            .position(|k| *k == key)
            .and_then(|i| u32::try_from(i).ok())
            .map(|i| first + i)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line, Point};

    fn screen(terminal: &Terminal) -> String {
        let grid = terminal.grid();
        let mut text = String::new();
        for line in 0..grid.screen_lines() {
            for column in 0..grid.columns() {
                let point = Point::new(Line(line as i32), Column(column));
                text.push(grid.grid()[point].c);
            }
            text.push('\n');
        }
        text
    }

    #[test]
    fn a_detached_terminal_keeps_what_is_typed_and_shows_what_is_fed() {
        let terminal = Terminal::detached(GridSize::DEFAULT);
        terminal.write(b"ls\r".to_vec());
        assert_eq!(terminal.written(), b"ls\r");
        terminal.feed(b"\x1b[31mciao\x1b[0m mondo");
        assert!(screen(&terminal).starts_with("ciao mondo"));
        assert_eq!(terminal.exit(), None);
        terminal.finish(Some(255));
        assert_eq!(terminal.exit(), Some(Exit { code: Some(255) }));
    }

    #[test]
    fn the_cursor_position_question_is_answered() {
        let terminal = Terminal::detached(GridSize::DEFAULT);
        terminal.feed(b"ab\x1b[6n");
        assert_eq!(terminal.written(), b"\x1b[1;3R");
    }

    #[test]
    fn resizing_changes_the_grid() {
        let terminal = Terminal::detached(GridSize::DEFAULT);
        let size = GridSize {
            columns: 100,
            lines: 30,
            ..GridSize::DEFAULT
        };
        terminal.resize(size);
        assert_eq!(terminal.size(), size);
        let grid = terminal.grid();
        assert_eq!((grid.columns(), grid.screen_lines()), (100, 30));
    }

    /// A real program in a real pseudo-console: its output, including what it prints right
    /// before exiting, ends up on the screen, and its exit code is known.
    #[test]
    fn a_program_runs_in_the_pseudo_console_and_its_last_lines_are_kept() {
        #[cfg(windows)]
        let (program, script) = (
            std::env::var_os("ComSpec").map_or_else(|| "cmd.exe".into(), PathBuf::from),
            ["/c", "echo uno& echo %HOSTCON_TEST%& echo fine& exit 3"],
        );
        #[cfg(not(windows))]
        let (program, script) = (
            PathBuf::from("/bin/sh"),
            ["-c", "echo uno; echo $HOSTCON_TEST; echo fine; exit 3"],
        );
        let job = TerminalJob {
            program,
            args: script.map(String::from).to_vec(),
            env: vec![("HOSTCON_TEST".into(), "due".into())],
        };
        let terminal = Terminal::start(&job, GridSize::DEFAULT, None).unwrap();
        let started = Instant::now();
        while terminal.exit().is_none() && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(terminal.exit(), Some(Exit { code: Some(3) }));
        let text = screen(&terminal);
        for word in ["uno", "due", "fine"] {
            assert!(text.contains(word), "{word} missing in:\n{text}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn letter_keys_have_their_us_scancodes() {
        assert_eq!(scancode(Key::Q), Some(0x10));
        assert_eq!(scancode(Key::Semicolon), Some(0x27));
        assert_eq!(scancode(Key::Slash), Some(0x35));
        assert_eq!(scancode(Key::Enter), None);
    }
}
