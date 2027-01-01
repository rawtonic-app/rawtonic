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
use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Mutex, PoisonError};

/// Names a device without keeping it alive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceKey(u64);

impl DeviceKey {
    pub fn of(device: &wgpu::Device) -> Self {
        Self(BuildHasherDefault::<DefaultHasher>::default().hash_one(device))
    }
}

/// The devices known to be lost ([`note_lost`]).
static LOST: Mutex<Vec<DeviceKey>> = Mutex::new(Vec::new());

/// A device has just started. A lost one before it may have had its key
/// (keys come from addresses, which are used again).
pub fn note_started(device: &wgpu::Device) {
    let key = DeviceKey::of(device);
    lost_devices().retain(|lost| *lost != key);
}

/// The driver took the device away (wgpu's device-lost callback; it may run
/// under wgpu's locks, so this takes only its own).
pub fn note_lost(key: DeviceKey) {
    let mut lost = lost_devices();
    if !lost.contains(&key) {
        lost.push(key);
    }
}

/// Whether this very device is known to be lost.
pub fn is_lost(device: &wgpu::Device) -> bool {
    key_is_lost(DeviceKey::of(device))
}

fn key_is_lost(key: DeviceKey) -> bool {
    lost_devices().contains(&key)
}

fn lost_devices() -> std::sync::MutexGuard<'static, Vec<DeviceKey>> {
    LOST.lock().unwrap_or_else(PoisonError::into_inner)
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
    let key = DeviceKey::of(device);
    if key_is_lost(key) {
        return Err(PollError::Lost);
    }
    catching_loss(key, || {
        #[cfg(feature = "test-support")]
        test_support::meet_loss(key);
        device.poll(poll_type)
    })
}

thread_local! {
    /// The device this thread polls now.
    static POLLED: Cell<Option<DeviceKey>> = const { Cell::new(None) };
}

fn catching_loss(
    key: DeviceKey,
    poll: impl FnOnce() -> Result<wgpu::PollStatus, wgpu::PollError>,
) -> Result<wgpu::PollStatus, PollError> {
    let outer = POLLED.replace(Some(key));
    let polled = catch_unwind(AssertUnwindSafe(poll));
    POLLED.set(outer);
    match polled {
        Ok(status) => status.map_err(PollError::Poll),
        Err(panic) if reports_loss(key, panic.as_ref()) => {
            note_lost(key);
            Err(PollError::Lost)
        }
        Err(panic) => resume_unwind(panic),
    }
}

/// Whether `panic` is wgpu's about the lost device `key` in `Device::poll`.
/// wgpu names the loss "Parent device is lost"; running out of memory there
/// loses the device too and is named otherwise, but its callback
/// ([`note_lost`]) came first.
fn reports_loss(key: DeviceKey, panic: &(dyn Any + Send)) -> bool {
    let text = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    text.starts_with("Error in Device::poll")
        && (text.contains("device is lost") || key_is_lost(key))
}

/// For panic hooks: whether the panic `info` tells of is a loss that [`poll`]
/// on this thread turns into an error, so that it is no crash to report.
pub fn handles_panic(info: &std::panic::PanicHookInfo<'_>) -> bool {
    POLLED
        .get()
        .is_some_and(|key| reports_loss(key, info.payload()))
}

/// A lost device without a driver reset.
#[cfg(feature = "test-support")]
pub mod test_support {
    use super::*;

    static MEETS_LOSS: Mutex<Vec<DeviceKey>> = Mutex::new(Vec::new());

    /// From now on wgpu "panics" in every poll of `device`, in the words it
    /// has for a device the driver took away.
    pub fn lose(device: &wgpu::Device) {
        MEETS_LOSS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(DeviceKey::of(device));
    }

    pub(super) fn meet_loss(key: DeviceKey) {
        let lost = MEETS_LOSS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&key);
        if lost {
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

    fn caught(key: DeviceKey, message: &'static str) -> std::thread::Result<Result<(), PollError>> {
        catch_unwind(|| catching_loss(key, || panic!("{message}")).map(|_| ()))
    }

    #[test]
    fn a_loss_in_a_poll_is_an_error_and_stays_known() {
        let key = DeviceKey(1);
        assert!(!key_is_lost(key));
        assert!(matches!(caught(key, LOSS).unwrap(), Err(PollError::Lost)));
        assert!(key_is_lost(key));
        assert_eq!(
            String::from(PollError::Lost),
            rawtonic_runtime::gpu_memory::GPU_DEVICE_LOST
        );
    }

    #[test]
    fn another_panic_goes_on_unchanged() {
        let key = DeviceKey(2);
        note_lost(key);
        for message in [
            "a completion callback failed",
            "device is lost, says a test",
        ] {
            let panic = caught(key, message).expect_err("the panic goes on");
            assert_eq!(panic.downcast_ref::<String>().unwrap(), message);
        }
        // A poll that fails for another reason on a device nobody lost.
        let other = "Error in Device::poll: something else";
        assert!(caught(DeviceKey(3), other).is_err());
        assert!(!key_is_lost(DeviceKey(3)));
    }

    #[test]
    fn running_out_of_memory_in_a_poll_is_a_loss_once_the_callback_said_so() {
        let key = DeviceKey(4);
        note_lost(key);
        let text = "Error in Device::poll: Out of Memory";
        assert!(matches!(caught(key, text).unwrap(), Err(PollError::Lost)));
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
        let _ = caught(DeviceKey(5), LOSS);
        assert_eq!(HANDLED.take(), Some(true));
        let _ = caught(DeviceKey(5), "another");
        assert_eq!(HANDLED.take(), Some(false));
        let _ = catch_unwind(|| panic!("{LOSS}"));
        assert_eq!(HANDLED.take(), Some(false), "outside a poll");
    }

    #[test]
    fn a_started_device_is_not_lost_and_a_lost_one_is_not_polled() {
        let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        note_lost(DeviceKey::of(&device));
        let polled = poll(&device, wgpu::PollType::Poll);
        assert!(matches!(polled, Err(PollError::Lost)), "known to be lost");
        note_started(&device);
        assert!(poll(&device, wgpu::PollType::Poll).is_ok());
    }
}
