//! Report completion in submission order without holding the device fence
//! lock or waiting for the current frame in the preview worker.
use super::GpuContext;
use rawtonic_rawdecode::gpu_poll::poll;
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Frames handed to the GPU and not finished by it.
#[derive(Default)]
struct Unfinished {
    frames: Mutex<usize>,
    ended: Condvar,
}

impl Unfinished {
    /// One more frame, until the returned guard is dropped.
    fn begin(self: &Arc<Self>) -> UnfinishedFrame {
        *self.frames.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        UnfinishedFrame(Arc::clone(self))
    }

    fn wait(&self, limit: Duration) {
        let frames = self.frames.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self
            .ended
            .wait_timeout_while(frames, limit, |frames| *frames > 0);
    }
}

struct UnfinishedFrame(Arc<Unfinished>);

impl Drop for UnfinishedFrame {
    fn drop(&mut self) {
        *self.0.frames.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        self.0.ended.notify_all();
    }
}

/// The longest a frame is waited for: a lost device never finishes one.
const FRAME_LIMIT: Duration = Duration::from_millis(500);

struct Frame {
    device: Arc<wgpu::Device>,
    unfinished: UnfinishedFrame,
    done: mpsc::Receiver<()>,
    notify: Box<dyn FnOnce() + Send>,
}

/// One frame being polled and one waiting. Apply back pressure if rendering
/// outruns the device, rather than accumulating obsolete frames indefinitely.
pub struct FrameCompletions {
    frames: mpsc::SyncSender<Frame>,
    unfinished: Arc<Unfinished>,
}

impl Default for FrameCompletions {
    fn default() -> Self {
        let (send, receive) = mpsc::sync_channel::<Frame>(1);
        rawtonic_runtime::spawn_render_thread("preview-ready", move || {
            for frame in receive {
                let start = Instant::now();
                let mut lost = false;
                loop {
                    lost = lost || poll(&frame.device, wgpu::PollType::Poll).is_err();
                    if lost
                        || start.elapsed() >= FRAME_LIMIT
                        || !matches!(
                            frame.done.recv_timeout(Duration::from_micros(200)),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        )
                    {
                        break;
                    }
                }
                // A lost device never drew it: the recovery's frame is the
                // next one to announce.
                if !lost {
                    (frame.notify)();
                }
                // After the notice: what it says of this frame's time holds
                // for the next one.
                drop(frame.unfinished);
            }
        });
        Self {
            frames: send,
            unfinished: Arc::default(),
        }
    }
}

impl FrameCompletions {
    pub fn after_submission(&self, ctx: &GpuContext, notify: impl FnOnce() + Send + 'static) {
        let (tx, done) = mpsc::channel();
        ctx.queue.on_submitted_work_done(move || {
            let _ = tx.send(());
        });
        let frame = Frame {
            device: ctx.device.clone(),
            unfinished: self.unfinished.begin(),
            done,
            notify: Box::new(notify),
        };
        if let Err(error) = self.frames.send(frame) {
            (error.0.notify)();
        }
    }

    /// Waits until the GPU has finished every frame handed over. The preview
    /// worker does so after each frame of a drag, before it takes the next
    /// request: frames queued behind a slow one (three on an M4 Pro in a
    /// large window) only showed slider values of 60 to 100 ms ago, and the
    /// newest value had to wait for them (BIGDRAG1).
    pub fn wait_until_finished(&self) {
        self.unfinished.wait(FRAME_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_ends_with_the_last_unfinished_frame() {
        let unfinished = Arc::new(Unfinished::default());
        // Nothing on the GPU: no wait.
        unfinished.wait(Duration::from_secs(60));
        let frames = [unfinished.begin(), unfinished.begin()];
        let (ended, last) = mpsc::channel();
        let waiting = std::thread::spawn({
            let unfinished = Arc::clone(&unfinished);
            move || {
                unfinished.wait(Duration::from_secs(60));
                last.try_recv().is_ok()
            }
        });
        let [first, second] = frames;
        drop(first);
        ended.send(()).unwrap();
        drop(second);
        assert!(waiting.join().unwrap(), "waited for the last frame only");
    }

    /// DEVLOSS2: the thread drops the frame of a lost device, which nobody
    /// will see, and goes on with the next one (wgpu's panic in the poll
    /// ended it).
    #[test]
    fn a_lost_device_does_not_end_the_thread() {
        let context = || {
            let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            GpuContext {
                limits: device.limits(),
                device: Arc::new(device),
                queue: Arc::new(queue),
                display: Default::default(),
                display_space: Default::default(),
            }
        };
        let (lost, new) = (context(), context());
        rawtonic_rawdecode::gpu_poll::test_support::lose(&lost.device);
        let completions = FrameCompletions::default();
        for (context, drawn) in [(&lost, false), (&lost, false), (&new, true)] {
            let (tx, announced) = mpsc::channel();
            completions.after_submission(context, move || tx.send(()).unwrap());
            let announced = announced.recv_timeout(Duration::from_secs(10));
            let expected = if drawn {
                Ok(())
            } else {
                Err(mpsc::RecvTimeoutError::Disconnected)
            };
            assert_eq!(announced, expected);
        }
    }

    #[test]
    fn a_frame_that_never_ends_does_not_hold_the_worker() {
        let unfinished = Arc::new(Unfinished::default());
        let _lost = unfinished.begin();
        unfinished.wait(Duration::from_millis(1));
    }
}
