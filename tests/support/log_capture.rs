//! Parallel-safe capture for synchronous and current-thread Tokio tests.
//!
//! A permanent subscriber keeps process-wide callsite interest stable while each
//! test owns its thread-local output. Do not hold a capture across spawned tasks
//! or a multi-thread runtime: those need explicit capture-context propagation.
use std::{
    cell::RefCell,
    marker::PhantomData,
    rc::Rc,
    sync::{Arc, Mutex, Once},
};

type Buffer = Arc<Mutex<Vec<u8>>>;
thread_local! {
    static CURRENT: RefCell<Option<Buffer>> = const { RefCell::new(None) };
}

#[derive(Clone, Default)]
pub struct Capture(pub Buffer);

// Like a tracing default guard, this must be dropped on its installing thread.
pub struct CaptureGuard(PhantomData<Rc<()>>);
impl Drop for CaptureGuard {
    fn drop(&mut self) {
        CURRENT.with(|current| current.replace(None));
    }
}

struct Writer(Option<Buffer>);
impl std::io::Write for Writer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if let Some(buffer) = &self.0 {
            buffer.lock().unwrap().extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Capture {
    pub fn install() -> (Self, CaptureGuard) {
        static INIT: Once = Once::new();
        INIT.call_once(|| {
            let subscriber = tracing_subscriber::fmt()
                .with_writer(|| Writer(CURRENT.with(|current| current.borrow().clone())))
                .with_ansi(false)
                .without_time()
                .with_max_level(tracing::Level::TRACE)
                .finish();
            tracing::subscriber::set_global_default(subscriber).unwrap();
        });
        let capture = Self::default();
        CURRENT.with(|current| {
            let mut current = current.borrow_mut();
            assert!(current.is_none(), "nested log capture is not supported");
            *current = Some(capture.0.clone());
        });
        (capture, CaptureGuard(PhantomData))
    }

    pub fn lines(&self, needle: &str) -> Vec<String> {
        String::from_utf8(self.0.lock().unwrap().clone())
            .unwrap()
            .lines()
            .filter(|line| line.contains(needle))
            .map(str::to_owned)
            .collect()
    }
}

#[test]
fn concurrent_captures_keep_exact_output_across_reinstallation() {
    const THREADS: usize = 8;
    let barrier = std::sync::Barrier::new(THREADS);
    std::thread::scope(|scope| {
        for worker in 0..THREADS {
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                for round in 0..20 {
                    let (capture, guard) = Capture::install();
                    tracing::error!(worker, round, "capture isolation probe");
                    let lines = capture.lines("capture isolation probe");
                    assert_eq!(lines.len(), 1, "{lines:?}");
                    assert!(lines[0].contains(&format!("worker={worker} round={round}")));
                    drop(guard);
                    tracing::error!("outside capture");
                    assert_eq!(capture.lines("outside capture").len(), 0);
                }
            });
        }
    });
}
