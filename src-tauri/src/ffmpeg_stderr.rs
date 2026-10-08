//! Drena stderr sin bloquear stdout y conserva sólo los últimos 8 KiB.
use std::{
    collections::VecDeque,
    io::{self, Read},
    process::{Child, ExitStatus},
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
};

const MAX_STDERR_BYTES: usize = 8 * 1024;

#[derive(Default)]
struct StderrTail(VecDeque<u8>);

impl StderrTail {
    fn append(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if self.0.len() == MAX_STDERR_BYTES {
                self.0.pop_front();
            }
            self.0.push_back(*byte);
        }
    }

    fn text(&self) -> Option<String> {
        let bytes: Vec<_> = self.0.iter().copied().collect();
        let text = String::from_utf8_lossy(&bytes).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

pub(crate) struct FfmpegCapture {
    child: Child,
    tail: Arc<Mutex<StderrTail>>,
    reader: Option<JoinHandle<()>>,
}

impl FfmpegCapture {
    pub(crate) fn new(mut child: Child) -> Result<Self, String> {
        let tail = Arc::new(Mutex::new(StderrTail::default()));
        let Some(mut stderr) = child.stderr.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("FFmpeg no expuso stderr".into());
        };
        let reader_tail = Arc::clone(&tail);
        let reader = thread::Builder::new()
            .name("maski-ffmpeg-stderr".into())
            .spawn(move || {
                let mut bytes = [0; 1024];
                loop {
                    match stderr.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(count) => {
                            if let Ok(mut tail) = reader_tail.lock() {
                                tail.append(&bytes[..count]);
                            }
                        }
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
            });
        match reader {
            Ok(reader) => Ok(Self {
                child,
                tail,
                reader: Some(reader),
            }),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(format!("No se pudo leer stderr de FFmpeg: {error}"))
            }
        }
    }

    pub(crate) fn has_exited(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }

    /// Espera la terminación natural y recoge el lector sin matar al hijo.
    pub(crate) fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self.child.wait()?;
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        Ok(status)
    }

    pub(crate) fn finish(&mut self) -> Option<String> {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        self.tail.lock().ok().and_then(|tail| tail.text())
    }
}

impl Drop for FfmpegCapture {
    fn drop(&mut self) {
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };

    #[test]
    fn drains_large_stderr_and_reaps_the_child() {
        let child = Command::new("sh")
            .args([
                "-c",
                "head -c 1048576 /dev/zero >&2; printf '\\nultimo error\\n' >&2",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut process = FfmpegCapture::new(child).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !process.has_exited() {
            assert!(Instant::now() < deadline, "stderr bloqueó al proceso");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(process.finish().unwrap().ends_with("ultimo error"));
        assert!(process.tail.lock().unwrap().0.len() <= MAX_STDERR_BYTES);
        assert!(process.reader.is_none());
        assert!(process.child.try_wait().unwrap().is_some());
    }

    #[test]
    fn waits_for_natural_exit_and_keeps_the_error_tail() {
        let child = Command::new("sh")
            .args(["-c", "printf 'error final' >&2; exit 7"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut process = FfmpegCapture::new(child).unwrap();
        assert_eq!(process.wait().unwrap().code(), Some(7));
        assert!(process.reader.is_none());
        assert_eq!(process.finish().as_deref(), Some("error final"));
    }

    #[test]
    fn keeps_a_bounded_tail_with_lossy_utf8() {
        let mut tail = StderrTail::default();
        assert_eq!(tail.text(), None);
        tail.append(&vec![0xff; MAX_STDERR_BYTES * 2]);
        tail.append(b"\nerror final\n");
        assert_eq!(tail.0.len(), MAX_STDERR_BYTES);
        assert!(tail.text().unwrap().ends_with("error final"));
    }
}
