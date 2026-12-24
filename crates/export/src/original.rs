//! The original of an export.

/// Where a test can act on the original while its export runs.
#[cfg(test)]
pub(crate) mod points {
    use std::cell::RefCell;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum Point {
        /// Decoded; nothing else of the render was read yet.
        Decoded,
        /// The render has its base look; the metadata is not read yet.
        Developed,
        /// The metadata is read and the file encoded, or about to stream.
        Described,
    }

    type Hook = Box<dyn FnMut(Point)>;
    thread_local! {
        static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
    }

    pub(crate) struct Installed;

    impl Drop for Installed {
        fn drop(&mut self) {
            HOOK.with(|hook| hook.borrow_mut().take());
        }
    }

    /// Calls `hook` at every point this thread's exports reach, until the
    /// returned guard is dropped.
    pub(crate) fn on(hook: impl FnMut(Point) + 'static) -> Installed {
        HOOK.with(|slot| *slot.borrow_mut() = Some(Box::new(hook)));
        Installed
    }

    pub(crate) fn reach(point: Point) {
        HOOK.with(|hook| {
            if let Some(hook) = hook.borrow_mut().as_mut() {
                hook(point);
            }
        });
    }
}
