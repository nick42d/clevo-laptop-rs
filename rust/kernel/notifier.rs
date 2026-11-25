// SPDX-License-Identifier: GPL-2.0

#![expect(missing_docs, reason = "iterating")]

use crate::{
    bindings,
    error,
    prelude::*,
    sync::LockClassKey,
    types::Opaque, //
};
use core::{
    marker::{
        PhantomData,
        PhantomPinned, //
    },
    pin::Pin, //
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NotifyResult {
    Done,
    Ok,
    Stop,
    Bad,
}

impl NotifyResult {
    #[inline]
    fn into_raw(self) -> c_int {
        let raw = match self {
            Self::Done => bindings::NOTIFY_DONE,
            Self::Ok => bindings::NOTIFY_OK,
            Self::Stop => bindings::NOTIFY_STOP,
            Self::Bad => bindings::NOTIFY_BAD,
        };
        raw as c_int
    }

    #[inline]
    fn from_raw(raw: c_int) -> Self {
        match raw as u32 {
            bindings::NOTIFY_OK => Self::Ok,
            bindings::NOTIFY_STOP => Self::Stop,
            bindings::NOTIFY_BAD => Self::Bad,
            _ => Self::Done,
        }
    }
}

pub trait BlockingNotifierHandler<D: Sync = ()>: Send + Sync {
    fn notify(&self, action: usize, data: &D) -> NotifyResult;
}

#[pin_data]
pub struct BlockingNotifierHead<D: Sync = ()> {
    #[pin]
    head: Opaque<bindings::blocking_notifier_head>,
    _p: PhantomData<fn(D) -> D>,
    #[pin]
    _pin: PhantomPinned,
}

// SAFETY: `blocking_notifier_head` is internally synchronized by its `rw_semaphore` for both
// registration/unregistration and chain traversal, and only passes `&D` (where `D: Sync`) to
// `Send + Sync` handlers.
unsafe impl<D: Sync> Send for BlockingNotifierHead<D> {}
// SAFETY: See `Send` impl above.
unsafe impl<D: Sync> Sync for BlockingNotifierHead<D> {}

impl<D: Sync> BlockingNotifierHead<D> {
    /// # Safety
    ///
    /// [`Self::init`] must be called exactly once before any other method is used.
    pub const unsafe fn new_uninit() -> Self {
        Self {
            head: Opaque::uninit(),
            _p: PhantomData,
            _pin: PhantomPinned,
        }
    }

    /// # Safety
    ///
    /// Must be called at most once before any other method on `self`, while `self` is pinned.
    pub unsafe fn init(&'static self, name: &'static CStr, key: Pin<&'static LockClassKey>) {
        let slot = self.head.get();
        // SAFETY: `slot` points to valid uninitialized storage for `blocking_notifier_head`, and
        // `name` / `key` are `'static`.
        unsafe {
            bindings::__init_rwsem(&raw mut (*slot).rwsem, name.as_char_ptr(), key.as_ptr());
            (*slot).head = core::ptr::null_mut();
        }
    }

    fn as_raw(&self) -> *mut bindings::blocking_notifier_head {
        self.head.get()
    }

    /// # Safety
    ///
    /// Callers must not `mem::forget()` the returned [`BlockingNotifierRegistration`] or otherwise
    /// prevent its [`Drop`] implementation from running.
    pub unsafe fn register<'head, 'h, H, E>(
        &'head self,
        priority: i32,
        handler: impl PinInit<H, E> + 'h,
    ) -> impl PinInit<BlockingNotifierRegistration<'head, H, D>, Error> + 'h
    where
        H: BlockingNotifierHandler<D> + 'h,
        'head: 'h,
        Error: From<E>,
    {
        BlockingNotifierRegistration::new(self, priority, handler)
    }

    pub fn call_chain(&self, action: usize, data: &D) -> NotifyResult {
        let ptr = core::ptr::from_ref(data).cast_mut().cast::<c_void>();
        // SAFETY: `self.as_raw()` is an initialized `blocking_notifier_head`, and `ptr` is valid
        // for shared read-only access for the duration of `blocking_notifier_call_chain`.
        let ret = unsafe {
            bindings::blocking_notifier_call_chain(self.as_raw(), action as c_ulong, ptr)
        };
        NotifyResult::from_raw(ret)
    }
}

#[pin_data(PinnedDrop)]
pub struct BlockingNotifierRegistration<'head, H: BlockingNotifierHandler<D>, D: Sync = ()> {
    head: &'head BlockingNotifierHead<D>,
    #[pin]
    nb: Opaque<bindings::notifier_block>,
    #[pin]
    handler: H,
}

// SAFETY: `BlockingNotifierRegistration` owns `H: Send + Sync` and unregisters synchronously via
// `blocking_notifier_chain_unregister` on drop, so it can be sent across threads.
unsafe impl<'head, H: BlockingNotifierHandler<D>, D: Sync> Send
    for BlockingNotifierRegistration<'head, H, D>
{
}

// SAFETY: Shared references only expose immutable access to the registration and `H: Sync`.
unsafe impl<'head, H: BlockingNotifierHandler<D>, D: Sync> Sync
    for BlockingNotifierRegistration<'head, H, D>
{
}

impl<'head, H: BlockingNotifierHandler<D>, D: Sync> BlockingNotifierRegistration<'head, H, D> {
    fn new<'h, E>(
        head: &'head BlockingNotifierHead<D>,
        priority: i32,
        handler: impl PinInit<H, E> + 'h,
    ) -> impl PinInit<Self, Error> + 'h
    where
        H: 'h,
        'head: 'h,
        Error: From<E>,
    {
        try_pin_init!(Self {
            head,
            handler <- handler,
            nb <- Opaque::try_ffi_init(|slot: *mut bindings::notifier_block| {
                // SAFETY: `slot` is valid for write and `Self` is pinned in place before
                // `blocking_notifier_chain_register` exposes `slot` to `call_chain`.
                unsafe {
                    slot.write(bindings::notifier_block {
                        notifier_call: Some(Self::notifier_callback),
                        next: core::ptr::null_mut(),
                        priority,
                    });
                    error::to_result(bindings::blocking_notifier_chain_register(
                        head.as_raw(),
                        slot,
                    ))
                }
            }),
        })
    }

    /// # Safety
    ///
    /// `nb` must point to the `nb` field of a live, pinned `BlockingNotifierRegistration<'head, H, D>`,
    /// and `data` must be the pointer passed to `BlockingNotifierHead::call_chain` for a live `&D`.
    unsafe extern "C" fn notifier_callback(
        nb: *mut bindings::notifier_block,
        action: c_ulong,
        data: *mut c_void,
    ) -> c_int {
        // SAFETY: `nb` is embedded in `Self` and remains valid while the chain holds `rwsem` read.
        let this = unsafe { &*crate::container_of!(Opaque::cast_from(nb), Self, nb) };
        // SAFETY: `BlockingNotifierHead::call_chain` passes a valid `D` pointer (including
        // dangling non-null aligned pointers for ZSTs like `()`).
        let data = unsafe { &*data.cast::<D>() };
        this.handler.notify(action as usize, data).into_raw()
    }
}

#[pinned_drop]
impl<H: BlockingNotifierHandler<D>, D: Sync> PinnedDrop for BlockingNotifierRegistration<'_, H, D> {
    fn drop(self: Pin<&mut Self>) {
        // SAFETY: `self.nb` was registered on `self.head` during initialization; unregistering
        // acquires `rwsem` write lock and drains all in-flight callbacks before `self.handler`
        // is dropped.
        unsafe {
            bindings::blocking_notifier_chain_unregister(self.head.as_raw(), self.nb.get());
        }
    }
}
