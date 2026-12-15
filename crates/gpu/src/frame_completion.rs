//! Report completion in submission order without holding the device fence
//! lock or waiting for the current frame in the preview worker.
use super::GpuContext;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

struct Frame {
    device: Arc<wgpu::Device>,
    done: mpsc::Receiver<()>,
    notify: Box<dyn FnOnce() + Send>,
}

/// One frame being polled and one waiting. Apply back pressure if rendering
/// outruns the device, rather than accumulating obsolete frames indefinitely.
pub struct FrameCompletions(mpsc::SyncSender<Frame>);

impl Default for FrameCompletions {
    fn default() -> Self {
        let (send, receive) = mpsc::sync_channel::<Frame>(1);
        rawtonic_runtime::spawn_render_thread("preview-ready", move || {
            for frame in receive {
                let start = Instant::now();
                loop {
                    if frame.device.poll(wgpu::PollType::Poll).is_err()
                        || start.elapsed() >= Duration::from_millis(500)
                        || !matches!(
                            frame.done.recv_timeout(Duration::from_micros(200)),
                            Err(mpsc::RecvTimeoutError::Timeout)
                        )
                    {
                        break;
                    }
                }
                (frame.notify)();
            }
        });
        Self(send)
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
            done,
            notify: Box::new(notify),
        };
        if let Err(error) = self.0.send(frame) {
            (error.0.notify)();
        }
    }
}
