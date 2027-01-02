//! The one place where product code polls a GPU device ([`poll`]).
//!
//! `wgpu::Device::poll` panics once the driver has taken the device away: it
//! returns only a timeout and a wrong submission index as errors. In the app
//! that panic ended the thread that draws the Develop picture, and no photo
//! came back although the recovery had a new device working 2.5 s after the
//! loss (DEVLOSS1, measured on an RTX 3080 under Linux). Here a lost device
//! is an error the caller hands on ([`PollError::Lost`], as text
//! `gpu_memory::GPU_DEVICE_LOST`). Every other panic goes on unchanged, one
//! in a completion callback included.
//!
//! A device whose loss is known ([`note_lost`]) is not polled any more: work
//! on it never finishes, and NVIDIA's driver reports the loss to a
//! submission only, so whoever waited would wait until their time limit.

use std::any::Any;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
#[cfg(any(test, feature = "test-support"))]
use std::sync::Arc;
use std::sync::{Mutex, PoisonError, Weak};

/// Devices known by the address of their shared handle. wgpu's own identity
/// will not do: it counts per instance, and every device start makes an
/// instance, so a lost device and its successor are equal to wgpu. A `Weak`
/// keeps the address from being used again.
struct Devices(Mutex<Vec<Weak<wgpu::Device>>>);

impl Devices {
    const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    fn add(&self, device: Weak<wgpu::Device>) {
        let mut devices = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        devices.retain(|known| known.strong_count() > 0);
        devices.push(device);
    }

    fn contains(&self, device: &wgpu::Device) -> bool {
        let devices = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        devices
            .iter()
            .any(|known| std::ptr::eq(known.as_ptr(), device))
    }
}

/// The devices known to be lost ([`note_lost`]).
static LOST: Devices = Devices::new();

/// The driver took the device away (wgpu's device-lost callback; it may run
/// under wgpu's locks, so this takes only its own).
pub fn note_lost(device: Weak<wgpu::Device>) {
    LOST.add(device);
}

/// Whether this very device, reached through its shared handle, is known to
/// be lost.
pub fn is_lost(device: &wgpu::Device) -> bool {
    LOST.contains(device)
}

/// Why [`poll`] gave no status.
#[derive(Debug)]
pub enum PollError {
    /// The driver took the device away; nothing on it finishes any more.
    Lost,
    /// wgpu's own error (a wait that timed out).
    Poll(wgpu::PollError),
}

impl std::fmt::Display for PollError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lost => f.write_str(rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST),
            Self::Poll(error) => write!(f, "Failed while polling the GPU: {error}"),
        }
    }
}

impl std::error::Error for PollError {}

impl From<PollError> for String {
    fn from(error: PollError) -> Self {
        error.to_string()
    }
}

/// `device.poll(poll_type)`, where a lost device is [`PollError::Lost`]
/// instead of a panic (see the module docs).
pub fn poll(
    device: &wgpu::Device,
    poll_type: wgpu::PollType,
) -> Result<wgpu::PollStatus, PollError> {
    if is_lost(device) {
        return Err(PollError::Lost);
    }
    catching_loss(|| {
        #[cfg(any(test, feature = "test-support"))]
        test_support::meet_loss(device);
        device.poll(poll_type)
    })
}

thread_local! {
    /// Whether this thread is in [`poll`] now.
    static POLLING: Cell<bool> = const { Cell::new(false) };
}

fn catching_loss(
    poll: impl FnOnce() -> Result<wgpu::PollStatus, wgpu::PollError>,
) -> Result<wgpu::PollStatus, PollError> {
    let outer = POLLING.replace(true);
    let polled = catch_unwind(AssertUnwindSafe(poll));
    POLLING.set(outer);
    match polled {
        Ok(status) => status.map_err(PollError::Poll),
        Err(panic) if reports_loss(panic.as_ref()) => Err(PollError::Lost),
        Err(panic) => resume_unwind(panic),
    }
}

/// Whether `panic` is wgpu's about a lost device in `Device::poll`. Running
/// out of memory there loses the device too (wgpu-core `handle_hal_error`).
fn reports_loss(panic: &(dyn Any + Send)) -> bool {
    let text = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    text.starts_with("Error in Device::poll")
        && (text.contains("Parent device is lost") || text.contains("Not enough memory left"))
}

/// For panic hooks: whether the panic `info` tells of is a loss that [`poll`]
/// on this thread turns into an error, so that it is no crash to report.
pub fn handles_panic(info: &std::panic::PanicHookInfo<'_>) -> bool {
    POLLING.get() && reports_loss(info.payload())
}

/// A lost device without a driver reset.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use super::*;

    static MEETS_LOSS: Devices = Devices::new();

    /// From now on wgpu "panics" in every poll of `device`, in the words it
    /// has for a device the driver took away.
    pub fn lose(device: &Arc<wgpu::Device>) {
        MEETS_LOSS.add(Arc::downgrade(device));
    }

    pub(super) fn meet_loss(device: &wgpu::Device) {
        if MEETS_LOSS.contains(device) {
            panic!(
                "Error in Device::poll: Validation Error\n\nCaused by:\n  Parent device is lost\n"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOSS: &str =
        "Error in Device::poll: Validation Error\n\nCaused by:\n  Parent device is lost\n";

    fn caught(message: &'static str) -> std::thread::Result<Result<(), PollError>> {
        catch_unwind(|| catching_loss(|| panic!("{message}")).map(|_| ()))
    }

    #[test]
    fn a_loss_in_a_poll_is_an_error() {
        let memory =
            "Error in Device::poll: Out of Memory\n\nCaused by:\n  Not enough memory left.\n";
        for message in [LOSS, memory] {
            assert!(matches!(caught(message).unwrap(), Err(PollError::Lost)));
        }
        assert_eq!(
            String::from(PollError::Lost),
            rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST
        );
    }

    #[test]
    fn another_panic_goes_on_unchanged() {
        for message in [
            "a completion callback failed",
            "Parent device is lost, says a test",
            "Error in Device::poll: something else",
        ] {
            let panic = caught(message).expect_err("the panic goes on");
            assert_eq!(panic.downcast_ref::<String>().unwrap(), message);
        }
    }

    #[test]
    fn the_panic_hook_knows_a_handled_loss() {
        // The hook is the process's: it only looks at this thread.
        thread_local!(static HANDLED: Cell<Option<bool>> = const { Cell::new(None) });
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            HANDLED.set(Some(handles_panic(info)));
            before(info);
        }));
        let _ = caught(LOSS);
        assert_eq!(HANDLED.take(), Some(true));
        let _ = caught("another");
        assert_eq!(HANDLED.take(), Some(false));
        let _ = catch_unwind(|| panic!("{LOSS}"));
        assert_eq!(HANDLED.take(), Some(false), "outside a poll");
    }

    /// The app's recovery: the new device comes from an instance of its own,
    /// so wgpu gives it the lost one's id. Work left over on the lost device
    /// must not make the new one count as lost.
    #[test]
    fn a_lost_device_is_not_polled_and_its_successor_is() {
        let start = || Arc::new(wgpu::Device::noop(&wgpu::DeviceDescriptor::default()).0);
        let (lost, new) = (start(), start());
        assert!(poll(&lost, wgpu::PollType::Poll).is_ok());
        note_lost(Arc::downgrade(&lost));
        for _ in 0..2 {
            assert!(matches!(
                poll(&lost, wgpu::PollType::Poll),
                Err(PollError::Lost)
            ));
            assert!(poll(&new, wgpu::PollType::Poll).is_ok());
        }
        assert!(is_lost(&lost) && !is_lost(&new));
    }
}
