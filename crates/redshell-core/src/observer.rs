//! Hooks into a running terminal session.
//!
//! The terminal engine calls these from its I/O thread; implementations
//! (the history recorder, plugin event bridges) must be cheap and must not
//! block.

/// Receives everything that flows through a session.
pub trait SessionObserver: Send {
    /// Raw bytes produced by the child process.
    fn on_output(&mut self, bytes: &[u8]);
    /// Raw bytes sent to the child (keystrokes, pastes).
    fn on_input(&mut self, _bytes: &[u8]) {}
    /// Grid size change.
    fn on_resize(&mut self, _cols: u16, _rows: u16) {}
    /// Title set via OSC 0/2.
    fn on_title(&mut self, _title: &str) {}
    /// Working directory reported via OSC 7.
    fn on_cwd(&mut self, _cwd: &str) {}
    /// A command line was submitted (OSC 133 or best-effort detection).
    fn on_command(&mut self, _command: &str) {}
    /// Child exited.
    fn on_exit(&mut self, _code: Option<i32>) {}
    /// The program rang the bell (BEL).
    fn on_bell(&mut self) {}
    /// The program asked for a desktop notification (OSC 9 / OSC 777).
    fn on_notification(&mut self, _title: Option<&str>, _body: &str) {}
    /// The program switched to (`true`) or back from the alternate screen.
    /// Called after the [`Self::on_output`] that switched it.
    fn on_alt_screen(&mut self, _active: bool) {}
}

/// Fans one stream out to several observers.
#[derive(Default)]
pub struct ObserverSet {
    observers: Vec<Box<dyn SessionObserver>>,
}

impl ObserverSet {
    pub fn push(&mut self, observer: Box<dyn SessionObserver>) {
        self.observers.push(observer);
    }

    pub fn is_empty(&self) -> bool {
        self.observers.is_empty()
    }
}

macro_rules! fan_out {
    ($($name:ident($($arg:ident: $ty:ty),*)),* $(,)?) => {
        impl SessionObserver for ObserverSet {
            $(fn $name(&mut self, $($arg: $ty),*) {
                for o in &mut self.observers {
                    o.$name($($arg),*);
                }
            })*
        }
    };
}

fan_out! {
    on_output(bytes: &[u8]),
    on_input(bytes: &[u8]),
    on_resize(cols: u16, rows: u16),
    on_title(title: &str),
    on_cwd(cwd: &str),
    on_command(command: &str),
    on_exit(code: Option<i32>),
    on_bell(),
    on_notification(title: Option<&str>, body: &str),
    on_alt_screen(active: bool),
}
