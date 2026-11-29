use anyhow::{Result, bail};
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

pub fn mark_start() {
    START.get_or_init(Instant::now);
}

pub fn invocation_start() -> Instant {
    *START.get_or_init(Instant::now)
}

// Approximately -54 dBFS. This detects PCM onset, not a recognized word.
fn first_signal(samples: &[i16]) -> Option<usize> {
    samples.iter().position(|s| s.unsigned_abs() >= 64)
}

fn queue_full(queued: u64, incoming: usize, rate: u32) -> bool {
    queued + incoming as u64 > u64::from(rate) * 8
}

#[cfg(windows)]
mod windows {
    use super::*;
    use anyhow::{anyhow, ensure};
    use std::collections::VecDeque;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;

    #[repr(C)]
    struct Format {
        tag: u16,
        channels: u16,
        rate: u32,
        byte_rate: u32,
        align: u16,
        bits: u16,
        extra: u16,
    }

    #[repr(C)]
    struct Header {
        data: *mut i16,
        bytes: u32,
        recorded: u32,
        user: usize,
        flags: u32,
        loops: u32,
        next: *mut Header,
        reserved: usize,
    }

    #[repr(C)]
    struct Position {
        kind: u32,
        value: u32,
        spare: u32,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveOutOpen(
            handle: *mut usize,
            device: u32,
            format: *const Format,
            callback: usize,
            instance: usize,
            flags: u32,
        ) -> u32;
        fn waveOutPrepareHeader(handle: usize, header: *mut Header, size: u32) -> u32;
        fn waveOutWrite(handle: usize, header: *mut Header, size: u32) -> u32;
        fn waveOutUnprepareHeader(handle: usize, header: *mut Header, size: u32) -> u32;
        fn waveOutGetPosition(handle: usize, position: *mut Position, size: u32) -> u32;
        fn waveOutReset(handle: usize) -> u32;
        fn waveOutClose(handle: usize) -> u32;
        fn waveOutGetErrorTextW(error: u32, text: *mut u16, size: u32) -> u32;
    }

    const HEADER_SIZE: u32 = size_of::<Header>() as u32;
    fn check(code: u32, operation: &str) -> Result<()> {
        if code == 0 {
            return Ok(());
        }
        let mut message = [0u16; 256];
        unsafe {
            waveOutGetErrorTextW(code, message.as_mut_ptr(), 256);
        }
        let end = message
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(message.len());
        bail!(
            "{operation} failed ({code}): {}",
            String::from_utf16_lossy(&message[..end])
        )
    }

    struct Buffer {
        pcm: Box<[i16]>,
        header: Box<Header>,
    }

    pub struct Player {
        device: usize,
        rate: u32,
        submitted: u64,
        queued_frames: u64,
        queue: VecDeque<Buffer>,
        onset: Arc<AtomicU64>,
        stop: Arc<AtomicBool>,
        monitor: Option<JoinHandle<()>>,
    }

    impl Player {
        pub fn new(rate: u32) -> Result<Self> {
            mark_start();
            ensure!(
                rate > 0 && rate <= u32::MAX / 2,
                "invalid sample rate {rate}"
            );
            let format = Format {
                tag: 1,
                channels: 1,
                rate,
                byte_rate: rate * 2,
                align: 2,
                bits: 16,
                extra: 0,
            };
            let mut device = 0;
            check(
                unsafe { waveOutOpen(&mut device, u32::MAX, &format, 0, 0, 0) },
                "open audio output",
            )?;
            Ok(Self {
                device,
                rate,
                submitted: 0,
                queued_frames: 0,
                queue: VecDeque::new(),
                onset: Arc::new(AtomicU64::new(u64::MAX)),
                stop: Arc::new(AtomicBool::new(false)),
                monitor: None,
            })
        }

        fn reap(&mut self) -> Result<()> {
            while let Some(buffer) = self.queue.front_mut() {
                let result = unsafe {
                    waveOutUnprepareHeader(self.device, &mut *buffer.header, HEADER_SIZE)
                };
                if result == 33 {
                    break;
                } // WAVERR_STILLPLAYING
                check(result, "release audio buffer")?;
                self.queued_frames -= buffer.pcm.len() as u64;
                self.queue.pop_front();
            }
            Ok(())
        }

        pub fn push(&mut self, samples: &[i16]) -> Result<()> {
            // Short WinMM headers let a long paragraph relinquish memory progressively.
            // Only a full queue makes the producer wait; the first header starts immediately.
            for block in samples.chunks(self.rate.div_ceil(4) as usize) {
                self.reap()?;
                while queue_full(self.queued_frames, block.len(), self.rate) {
                    thread::sleep(Duration::from_millis(3));
                    self.reap()?;
                }
                self.enqueue(block)?;
            }
            Ok(())
        }

        fn enqueue(&mut self, samples: &[i16]) -> Result<()> {
            let bytes = u32::try_from(samples.len())
                .ok()
                .and_then(|n| n.checked_mul(2))
                .ok_or_else(|| anyhow!("audio buffer too large"))?;
            let mut pcm: Box<[i16]> = samples.into();
            let mut header = Box::new(Header {
                data: pcm.as_mut_ptr(),
                bytes,
                recorded: 0,
                user: 0,
                flags: 0,
                loops: 0,
                next: std::ptr::null_mut(),
                reserved: 0,
            });
            check(
                unsafe { waveOutPrepareHeader(self.device, &mut *header, HEADER_SIZE) },
                "prepare audio buffer",
            )?;
            self.queue.push_back(Buffer { pcm, header });
            self.queued_frames += samples.len() as u64;
            let buffer = self.queue.back_mut().unwrap();
            check(
                unsafe { waveOutWrite(self.device, &mut *buffer.header, HEADER_SIZE) },
                "queue audio buffer",
            )?;
            if self.monitor.is_none()
                && let Some(offset) = first_signal(samples)
            {
                self.monitor(self.submitted + offset as u64);
            }
            self.submitted += samples.len() as u64;
            Ok(())
        }

        // Timestamp the first observed device position past the threshold frame.
        // Driver granularity, polling and downstream device latency affect this estimate.
        fn monitor(&mut self, frame: u64) {
            let device = self.device;
            let rate = self.rate;
            let onset = self.onset.clone();
            let stop = self.stop.clone();
            self.monitor = Some(thread::spawn(move || {
                loop {
                    let mut pos = Position {
                        kind: 2,
                        value: 0,
                        spare: 0,
                    };
                    if unsafe { waveOutGetPosition(device, &mut pos, size_of::<Position>() as u32) }
                        != 0
                    {
                        return;
                    }
                    let cursor = match pos.kind {
                        1 => pos.value as u64 * rate as u64 / 1000,
                        2 => pos.value as u64,
                        4 => pos.value as u64 / 2,
                        _ => return,
                    };
                    if cursor > frame {
                        onset.store(
                            START.get().unwrap().elapsed().as_micros() as u64,
                            Ordering::Release,
                        );
                        return;
                    }
                    if stop.load(Ordering::Acquire) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            }));
        }

        pub fn finish(&mut self) -> Result<()> {
            while !self.queue.is_empty() {
                self.reap()?;
                if !self.queue.is_empty() {
                    thread::sleep(Duration::from_millis(3));
                }
            }
            self.stop_monitor();
            Ok(())
        }

        fn stop_monitor(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(handle) = self.monitor.take() {
                let _ = handle.join();
            }
        }

        pub fn first_speech_ms(&self) -> Option<f64> {
            let micros = self.onset.load(Ordering::Acquire);
            (micros != u64::MAX).then_some(micros as f64 / 1000.0)
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            self.stop_monitor();
            unsafe {
                waveOutReset(self.device);
            }
            let _ = self.reap();
            // A driver that still owns a buffer must never see freed memory.
            for pending in self.queue.drain(..) {
                std::mem::forget(pending);
            }
            unsafe {
                waveOutClose(self.device);
            }
        }
    }
}

#[cfg(windows)]
pub use windows::Player;

#[cfg(not(windows))]
pub struct Player;

#[cfg(not(windows))]
impl Player {
    pub fn new(_: u32) -> Result<Self> {
        bail!("live playback requires Windows")
    }
    pub fn push(&mut self, _: &[i16]) -> Result<()> {
        bail!("live playback requires Windows")
    }
    pub fn finish(&mut self) -> Result<()> {
        Ok(())
    }
    pub fn first_speech_ms(&self) -> Option<f64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn playback_queue_allows_eight_seconds_including_the_next_buffer() {
        let rate = 22050;
        assert!(!queue_full(0, 5513, rate));
        assert!(!queue_full(8 * 22050 - 5513, 5513, rate));
        assert!(queue_full(8 * 22050 - 5512, 5513, rate));
    }

    #[test]
    fn detects_onset_after_leading_quiet_frames() {
        assert_eq!(first_signal(&[0, 63, -63]), None);
        assert_eq!(first_signal(&[0, -64, 100]), Some(1));
        assert_eq!(first_signal(&[i16::MIN]), Some(0));
    }
}
