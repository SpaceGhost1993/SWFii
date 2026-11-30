//! Compatibility diagnostics: bounded ring buffers for AVM trace output,
//! Ruffle warnings and errors (incl. uncaught ActionScript errors, which Ruffle
//! reports through `tracing`), and input events. Nothing is printed per event:
//! the UI renders the buffers on demand, so chatty games cost almost nothing.
use ruffle_core::backend::log::LogBackend;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Mutex;

pub struct Ring {
    pub lines: VecDeque<String>,
    pub total: u64,
    cap: usize,
}
impl Ring {
    const fn new(cap: usize) -> Self {
        Self { lines: VecDeque::new(), total: 0, cap }
    }
    pub fn push(&mut self, s: &str) {
        self.total += 1;
        if self.lines.len() == self.cap {
            self.lines.pop_front();
        }
        let mut t: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).take(160).collect();
        if s.chars().count() > 160 {
            t.push('~');
        }
        self.lines.push_back(t);
    }
    pub fn clear(&mut self) {
        self.lines.clear();
        self.total = 0;
    }
}

pub struct Diag {
    pub trace: Ring,
    pub warn: Ring,
    pub error: Ring,
    pub input: Ring,
    /// Mission #6: resource loads (fetch ok / missing / denied, getURL).
    pub net: Ring,
}
pub static DIAG: Mutex<Diag> =
    Mutex::new(Diag { trace: Ring::new(8), warn: Ring::new(6), error: Ring::new(6), input: Ring::new(8), net: Ring::new(8) });

pub fn with<R>(f: impl FnOnce(&mut Diag) -> R) -> R {
    let mut g = DIAG.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}
pub fn reset() {
    with(|d| {
        d.trace.clear();
        d.warn.clear();
        d.error.clear();
        d.input.clear();
        d.net.clear();
    })
}

/// Mission 31: called when a game unloads. Frees every line AND each ring's buffer. Lines are created while a
/// game runs, so they sit at scattered addresses inside that game's freed heap and split it into smaller holes
/// until the next game reached diag::reset() at stage 5 (after its SWF was already read and parsed). The rings
/// are only shown on in-game pages, so nothing visible is lost.
pub fn release() {
    with(|d| {
        for r in [&mut d.trace, &mut d.warn, &mut d.error, &mut d.input, &mut d.net] {
            r.lines = VecDeque::new();
            r.total = 0;
        }
    })
}

static NET_ECHO: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Records a navigator event (and prints it as "  net ..." in host tools).
pub fn net(msg: &str) {
    if NET_ECHO.load(std::sync::atomic::Ordering::Relaxed) {
        println!("  net {msg}");
    }
    with(|d| d.net.push(msg));
}

/// Mission 118: a warning/error line for the opt-in SD trace log, unless it repeats the previous one (Run 3 warns
/// "Unknown tag code" every frame, which filled the bounded log before anything else happened).
fn trace_log_once(line: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    if !crate::m117::trace_log_on() {
        return;
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != line {
        last.clear();
        last.push_str(line);
        drop(last);
        crate::m117::trace_log(line);
    }
}

/// Ruffle LogBackend: AVM1/AVM2 `trace()` and AVM warnings.
pub struct DiagLog {
    /// Optional immediate echo (host tools print traces to stdout).
    pub echo: Option<fn(&str)>,
}
impl LogBackend for DiagLog {
    fn avm_trace(&self, message: &str) {
        for l in message.split('\n') {
            if let Some(e) = self.echo {
                e(&format!("  > {l}"));
            }
            crate::m117::trace_log(l); // Mission 117: opt-in SD trace log (m117-trace-log.txt)
            with(|d| d.trace.push(l));
        }
    }
    fn avm_warning(&self, message: &str) {
        if let Some(e) = self.echo {
            e(&format!("  ! {message}"));
        }
        trace_log_once(&format!("AVM WARN {message}")); // Mission 118 (see DiagSubscriber::event)
        with(|d| d.warn.push(message));
    }
}

/// Minimal `tracing` subscriber keeping WARN and ERROR events only.
/// `register_callsite` returns `never` for more verbose levels, so disabled
/// log statements in Ruffle cost a single cached check.
pub struct DiagSubscriber {
    pub echo: Option<fn(&str)>,
}
struct Msg(String);
impl tracing::field::Visit for Msg {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, "{value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}
impl tracing::Subscriber for DiagSubscriber {
    fn register_callsite(&self, m: &'static tracing::Metadata<'static>) -> tracing::subscriber::Interest {
        if self.enabled(m) { tracing::subscriber::Interest::always() } else { tracing::subscriber::Interest::never() }
    }
    fn enabled(&self, m: &tracing::Metadata<'_>) -> bool {
        *m.level() <= tracing::Level::WARN
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::WARN)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, e: &tracing::Event<'_>) {
        let mut m = Msg(String::new());
        e.record(&mut m);
        let is_err = *e.metadata().level() == tracing::Level::ERROR;
        if let Some(echo) = self.echo {
            echo(&format!("  {} {}", if is_err { "ERROR" } else { "warn" }, m.0));
        }
        // Mission 118: the opt-in SD trace log (m117-trace-log.txt) also gets Ruffle errors and warnings
        trace_log_once(&format!("{} {}", if is_err { "ERROR" } else { "WARN" }, m.0));
        with(|d| if is_err { d.error.push(&m.0) } else { d.warn.push(&m.0) });
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Install the subscriber once per process.
pub fn install(echo: Option<fn(&str)>) {
    NET_ECHO.store(echo.is_some() && cfg!(not(target_os = "rvl-ios")), std::sync::atomic::Ordering::Relaxed);
    let _ = tracing::subscriber::set_global_default(DiagSubscriber { echo });
}
