// SPDX-License-Identifier: AGPL-3.0-or-later
//! One wgpu instance is created at a time in this process (task GPULOCK1).
//! Two threads creating one at once crash NVIDIA's Vulkan loader on Linux
//! (a null call under `vkEnumerateInstanceExtensionProperties`, seen in the
//! GPU tests). The start of the graphics and the look for an integrated GPU
//! before a large AI model loads each create one, on threads of their own.

use std::sync::{Mutex, MutexGuard, PoisonError};

static CREATING: Mutex<()> = Mutex::new(());

/// The turn to create a wgpu instance and list its adapters, kept until the
/// returned value is dropped. Never hold it while a device or a surface is
/// made, a shader compiles or a model loads, and take no other lock under
/// it: it is always the innermost one, so no order of locks can deadlock.
/// It guards no data, so a panic under it leaves nothing to repair.
#[must_use = "the turn lasts only while this lives"]
pub fn creating() -> MutexGuard<'static, ()> {
    CREATING.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_under_the_turn_leaves_it_usable() {
        let panicked = std::thread::spawn(|| {
            let _turn = creating();
            panic!("on purpose");
        })
        .join();
        assert!(panicked.is_err());
        drop(creating());
    }
}
