//! Terminal setup and restoration.

use anyhow::{Context, Result};
use crossterm::cursor::Show;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use ratatui::Terminal;
use ratatui::backend::{Backend, CrosstermBackend};
use std::io::{self, Stdout, Write};
use std::panic;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set while the interface owns the terminal, so that it is restored exactly once.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Set for as long as the interface is open, also while it lends the terminal.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Where log lines go. They are dropped while the interface is open: written to the
/// terminal they would be drawn over it, or over the agent it lent the terminal to when a
/// probe in the background fails. What a probe finds is shown by the interface itself.
pub(crate) fn log_writer() -> Box<dyn Write> {
    if OPEN.load(Ordering::SeqCst) {
        Box::new(io::sink())
    } else {
        Box::new(io::stderr())
    }
}

/// Keeps the log off the terminal while it lives.
struct LogMute;

impl LogMute {
    fn start() -> Self {
        OPEN.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for LogMute {
    fn drop(&mut self) {
        OPEN.store(false, Ordering::SeqCst);
    }
}

/// Installs the panic hook once per process.
static PANIC_HOOK: Once = Once::new();

/// Writes what takes over the screen. The shell screen is kept by the alternate buffer.
fn write_enter(out: &mut impl Write, mouse: bool) -> io::Result<()> {
    queue!(out, EnterAlternateScreen)?;
    if mouse {
        queue!(out, EnableMouseCapture)?;
    }
    out.flush()
}

/// Writes what starts or stops capturing the mouse.
fn write_mouse(out: &mut impl Write, mouse: bool) -> io::Result<()> {
    if mouse {
        execute!(out, EnableMouseCapture)
    } else {
        execute!(out, DisableMouseCapture)
    }
}

/// Writes what gives the screen back.
fn write_leave(out: &mut impl Write, mouse: bool) -> io::Result<()> {
    if mouse {
        queue!(out, DisableMouseCapture)?;
    }
    execute!(out, LeaveAlternateScreen, Show)
}

/// Takes the terminal over. On failure it is left as it was.
fn take_over(mouse: bool) -> Result<()> {
    enable_raw_mode().context("failed to enable terminal raw mode")?;
    ACTIVE.store(true, Ordering::SeqCst);
    if let Err(err) = write_enter(&mut io::stdout(), mouse) {
        restore(mouse);
        return Err(err).context("failed to enter alternate screen");
    }
    Ok(())
}

/// Gives the terminal back if the interface owns it. Safe to call more than once.
fn restore(mouse: bool) {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = disable_raw_mode();
        let _ = write_leave(&mut io::stdout(), mouse);
    }
}

/// Restores the terminal before a panic message is printed, so that it stays readable.
fn install_panic_hook() {
    PANIC_HOOK.call_once(|| {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            // Disabling the mouse is harmless when it was never captured.
            restore(true);
            previous(info);
        }));
    });
}

/// Something that can be taken over and has to be given back.
trait Device {
    fn take(&self) -> Result<()>;
    /// Must be safe to call more than once.
    fn give(&self);
}

/// The process's own terminal.
#[derive(Debug, Clone, Copy)]
struct Tty {
    mouse: bool,
}

impl Device for Tty {
    fn take(&self) -> Result<()> {
        take_over(self.mouse)
    }

    fn give(&self) {
        restore(self.mouse);
    }
}

/// Holds a device and gives it back on drop, which also covers errors and panics.
struct Held<D: Device> {
    device: D,
    taken: bool,
}

impl<D: Device> Held<D> {
    fn new(device: D) -> Result<Self> {
        device.take()?;
        Ok(Self {
            device,
            taken: true,
        })
    }

    /// Gives the device back until [`Self::reclaim`], if it is held.
    fn release(&mut self) {
        if std::mem::take(&mut self.taken) {
            self.device.give();
        }
    }

    /// Takes a released device again; whether it had been released.
    fn reclaim(&mut self) -> Result<bool> {
        if self.taken {
            return Ok(false);
        }
        self.device.take()?;
        self.taken = true;
        Ok(true)
    }
}

impl<D: Device> Drop for Held<D> {
    fn drop(&mut self) {
        self.release();
    }
}

/// The interface's hold on the terminal.
pub(super) struct TerminalGuard {
    pub(super) terminal: Terminal<CrosstermBackend<Stdout>>,
    held: Held<Tty>,
    // After `held`, so that the terminal is restored before the log returns to it.
    #[expect(
        dead_code,
        reason = "dropping it lets the log reach the terminal again"
    )]
    muted: LogMute,
}

impl TerminalGuard {
    pub(super) fn enter(mouse: bool) -> Result<Self> {
        install_panic_hook();
        let muted = LogMute::start();
        let held = Held::new(Tty { mouse })?;
        let terminal = Terminal::new(CrosstermBackend::new(io::stdout()))
            .context("failed to create ratatui terminal")?;
        Ok(Self {
            terminal,
            held,
            muted,
        })
    }

    /// Starts or stops capturing the mouse, now if the terminal is held.
    pub(super) fn set_mouse(&mut self, mouse: bool) -> Result<()> {
        if self.held.device.mouse != mouse {
            if self.held.taken {
                write_mouse(&mut io::stdout(), mouse).context("failed to set the mouse")?;
            }
            self.held.device.mouse = mouse;
        }
        Ok(())
    }

    /// Hands the terminal back to the shell screen, for example for an agent.
    pub(super) fn release(&mut self) {
        self.held.release();
    }

    /// Takes a released terminal again and redraws it from scratch.
    pub(super) fn reclaim(&mut self) -> Result<()> {
        if self.held.reclaim()? {
            // `Terminal::clear` asks the terminal where its cursor is and fails when no
            // answer comes. Clearing the screen and forgetting the last frame is enough.
            self.terminal
                .backend_mut()
                .clear()
                .context("failed to redraw the terminal")?;
            self.terminal.swap_buffers();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Escape sequences for the alternate screen and mouse capture.
    const ENTER_ALTERNATE: &str = "\x1b[?1049h";
    const LEAVE_ALTERNATE: &str = "\x1b[?1049l";
    const SHOW_CURSOR: &str = "\x1b[?25h";
    const MOUSE_ON: &str = "\x1b[?1000h";
    const MOUSE_OFF: &str = "\x1b[?1000l";

    fn written(write: impl FnOnce(&mut Vec<u8>) -> io::Result<()>) -> String {
        let mut out = Vec::new();
        write(&mut out).expect("write to memory");
        String::from_utf8(out).expect("escape sequences are text")
    }

    /// Records what was done to it.
    #[derive(Default)]
    struct Recorder(RefCell<Vec<&'static str>>);

    impl Device for &Recorder {
        fn take(&self) -> Result<()> {
            self.0.borrow_mut().push("take");
            Ok(())
        }

        fn give(&self) {
            self.0.borrow_mut().push("give");
        }
    }

    #[test]
    fn the_terminal_is_given_back_after_an_error() {
        let recorder = Recorder::default();
        let failing = || -> Result<()> {
            let _held = Held::new(&recorder)?;
            anyhow::bail!("draw failed")
        };
        assert!(failing().is_err());
        assert_eq!(*recorder.0.borrow(), ["take", "give"]);
    }

    #[test]
    fn the_terminal_is_given_back_during_a_panic() {
        let recorder = Recorder::default();
        let outcome = panic::catch_unwind(panic::AssertUnwindSafe(|| {
            let _held = Held::new(&recorder).expect("take");
            panic!("render bug");
        }));
        assert!(outcome.is_err());
        assert_eq!(*recorder.0.borrow(), ["take", "give"]);
    }

    #[test]
    fn a_released_terminal_is_given_back_once_and_can_be_taken_again() {
        let recorder = Recorder::default();
        {
            let mut held = Held::new(&recorder).expect("take");
            held.release();
            held.release();
            assert_eq!(*recorder.0.borrow(), ["take", "give"]);
            assert!(held.reclaim().expect("reclaim"));
            assert!(!held.reclaim().expect("already held"));
        }
        assert_eq!(*recorder.0.borrow(), ["take", "give", "take", "give"]);
    }

    #[test]
    fn dropping_a_released_terminal_does_not_give_it_back_again() {
        let recorder = Recorder::default();
        Held::new(&recorder).expect("take").release();
        assert_eq!(*recorder.0.borrow(), ["take", "give"]);
    }

    #[test]
    fn the_log_is_kept_off_the_terminal_only_while_the_interface_is_open() {
        let muted = LogMute::start();
        assert!(OPEN.load(Ordering::SeqCst));
        drop(muted);
        assert!(!OPEN.load(Ordering::SeqCst));
    }

    #[test]
    fn leaving_returns_to_the_shell_screen_with_a_cursor() {
        let enter = written(|out| write_enter(out, false));
        assert!(enter.contains(ENTER_ALTERNATE));
        assert!(!enter.contains(MOUSE_ON));
        let leave = written(|out| write_leave(out, false));
        assert!(leave.contains(LEAVE_ALTERNATE) && leave.contains(SHOW_CURSOR));
    }

    #[test]
    fn the_mouse_is_captured_only_when_asked_and_released_on_leave() {
        assert!(written(|out| write_enter(out, true)).contains(MOUSE_ON));
        assert!(written(|out| write_leave(out, true)).contains(MOUSE_OFF));
    }
}
