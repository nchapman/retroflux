//! Worker-thread callbacks use a stable handle, not the owner thread's
//! environment route. No pointers into a core's temporary arrays are retained.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use ash::vk;

use super::abi::{self, Image, Interface};
use super::context::Context;

// A small virtual swapchain keeps per-index resources distinct even for cores
// preparing the next frame on a worker. Retire a slot before publishing it.
pub(super) const SLOTS: u32 = 3;

#[derive(Clone, Copy)]
pub(super) struct Source {
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub view: vk::ImageView,
    #[cfg(all(target_os = "linux", feature = "gpu"))]
    pub view_type: vk::ImageViewType,
    pub image: vk::Image,
    pub layout: vk::ImageLayout,
    pub format: vk::Format,
    pub components: vk::ComponentMapping,
    pub range: vk::ImageSubresourceRange,
    pub family: u32,
}

#[derive(Default)]
pub(super) struct Frame {
    pub source: Option<Source>,
    pub waits: Vec<vk::Semaphore>,
    pub commands: Vec<vk::CommandBuffer>,
    pub signal: vk::Semaphore,
    error: Option<&'static str>,
    rejected: bool,
}

impl Frame {
    pub(super) fn has_work(&self) -> bool {
        !self.commands.is_empty() || !self.waits.is_empty() || self.signal != vk::Semaphore::null()
    }
}

#[cfg(any(test, all(target_os = "linux", feature = "gpu")))]
pub(super) fn finish_refresh(
    result: Result<(), &'static str>,
    retire: impl FnOnce() -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    // A failed refresh does not publish the next index. Retire the current
    // one before releasing in_flight, even if it was the next wait that failed.
    if result.is_err()
        && let Err(error) = retire()
    {
        retroflux_core::log!("Retiring failed Vulkan refresh: {error}");
    }
    result
}

#[cfg(any(test, all(target_os = "linux", feature = "gpu")))]
pub(super) fn acquired(
    result: Result<Option<u32>, Box<dyn std::error::Error>>,
    frame: Frame,
    submit: impl FnOnce(Frame) -> Result<(), &'static str>,
) -> Result<(Option<u32>, Frame), &'static str> {
    match result {
        Ok(image) => Ok((image, frame)),
        Err(error) => {
            retroflux_core::log!("Hardware video: {error}");
            // The video callback returns void. A failed swapchain doesn't
            // cancel the core's commands or its one-shot reuse signal.
            if frame.has_work()
                && error.downcast_ref::<vk::Result>() != Some(&vk::Result::ERROR_DEVICE_LOST)
                && let Err(error) = submit(frame)
            {
                retroflux_core::log!(
                    "Retiring core work after Vulkan acquisition failure: {error}"
                );
            }
            Err("acquiring Vulkan swapchain image")
        }
    }
}

#[derive(Default)]
pub(super) struct Shared {
    pending: Mutex<Frame>,
    index: AtomicU32,
    in_flight: Mutex<()>,
    queue_busy: Mutex<bool>,
    available: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn index(&self) -> u32 {
        self.index.load(Ordering::Acquire)
    }

    pub fn next_index(&self) -> u32 {
        (self.index() + 1) % SLOTS
    }

    // A rejected refresh stays rejected across transfer retries. Only new
    // setup from the core starts a clean frame, with no stale sync handles.
    pub(super) fn setup(&self) -> MutexGuard<'_, Frame> {
        let mut pending = lock(&self.pending);
        if pending.rejected {
            *pending = Frame::default();
        }
        pending
    }

    pub fn refresh(
        &self,
        repeat: bool,
        submit: impl FnOnce(Frame) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.refresh_checked(repeat, |_| Ok(()), submit)
    }

    pub fn refresh_checked<T>(
        &self,
        repeat: bool,
        prepare: impl FnOnce(Option<Source>) -> Result<T, &'static str>,
        submit: impl FnOnce(Frame) -> Result<(), &'static str>,
    ) -> Result<T, &'static str> {
        let _flight = lock(&self.in_flight);
        let (mut frame, prepared) = {
            let mut pending = lock(&self.pending);
            // Keep the source and its synchronization together until the
            // selected transfer path is ready. Setup failures can retry on CPU.
            if let Some(error) = pending.error {
                pending.rejected = true;
                return Err(error);
            }
            let prepared = prepare(pending.source)?;
            let frame = std::mem::take(&mut *pending);
            // A second hardware refresh can reference the same image, but
            // commands and binary semaphores must never be consumed twice.
            pending.source = frame.source;
            (frame, prepared)
        };
        if repeat || !frame.commands.is_empty() {
            frame.waits.clear();
        }
        if repeat {
            frame.source = None;
        }
        submit(frame)?;
        self.index.store(self.next_index(), Ordering::Release);
        Ok(prepared)
    }

    // A core may submit on any thread. A condition variable bridges separate
    // C lock/unlock calls without exporting or extending a MutexGuard lifetime.
    fn acquire(&self) {
        let mut busy = self
            .available
            .wait_while(lock(&self.queue_busy), |busy| *busy)
            .unwrap_or_else(|e| e.into_inner());
        *busy = true;
    }

    fn release(&self) {
        *lock(&self.queue_busy) = false;
        self.available.notify_one();
    }

    pub fn with_queue<T>(&self, submit: impl FnOnce() -> T) -> T {
        self.acquire();
        let result = submit();
        self.release();
        result
    }
}

// SAFETY contract for all callbacks below: handle is the immutable Arc data
// pointer returned in Interface, live from context_reset through context_destroy.
unsafe extern "C" fn set_image(
    handle: *mut c_void,
    image: *const Image<'_>,
    count: u32,
    waits: *const vk::Semaphore,
    family: u32,
) {
    // SAFETY: The interface handle is valid across worker threads. The image
    // descriptor, if present, is readable now. Never retain its pNext chain.
    let (shared, image) = unsafe { (&*handle.cast::<Shared>(), image.as_ref()) };
    let mut frame = shared.setup();
    frame.source = image.map(|image| Source {
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        view: image.view,
        #[cfg(all(target_os = "linux", feature = "gpu"))]
        view_type: image.info.view_type,
        image: image.info.image,
        layout: image.layout,
        format: image.info.format,
        range: image.info.subresource_range,
        components: image.info.components,
        family,
    });
    frame.waits.clear();
    // SAFETY: Nonempty wait lists are readable for the specified count.
    if !unsafe { append(&mut frame.waits, count, waits) } {
        frame.error = Some("invalid Vulkan wait semaphores");
    }
}

unsafe extern "C" fn set_command_buffers(
    handle: *mut c_void,
    count: u32,
    commands: *const vk::CommandBuffer,
) {
    // SAFETY: Callback handle as described above.
    let shared = unsafe { &*handle.cast::<Shared>() };
    let mut frame = shared.setup();
    // SAFETY: The core provides a readable command array for this call only.
    if !unsafe { append(&mut frame.commands, count, commands) } {
        frame.error = Some("invalid Vulkan command buffers");
    }
}

unsafe fn append<T: vk::Handle + Copy>(list: &mut Vec<T>, count: u32, data: *const T) -> bool {
    if count == 0 {
        return true;
    }
    if data.is_null() || (count as usize).saturating_add(list.len()) > 65536 {
        return false;
    }
    // SAFETY: Checked non-null and bounded; the callback supplies count handles.
    let items = unsafe { std::slice::from_raw_parts(data, count as usize) };
    if items.iter().any(|item| item.as_raw() == 0) {
        return false;
    }
    list.extend_from_slice(items);
    true
}

unsafe extern "C" fn set_signal_semaphore(handle: *mut c_void, signal: vk::Semaphore) {
    // SAFETY: Callback handle as described above.
    let shared = unsafe { &*handle.cast::<Shared>() };
    shared.setup().signal = signal;
}

unsafe extern "C" fn get_sync_index(handle: *mut c_void) -> u32 {
    // SAFETY: Callback handle as described above.
    let shared = unsafe { &*handle.cast::<Shared>() };
    shared.index()
}

unsafe extern "C" fn get_sync_index_mask(_: *mut c_void) -> u32 {
    (1 << SLOTS) - 1
}

unsafe extern "C" fn wait_sync_index(handle: *mut c_void) {
    // SAFETY: Callback handle as described above. Refresh holds this lock
    // through publication of a retired slot, or retirement of a failed frame.
    let shared = unsafe { &*handle.cast::<Shared>() };
    drop(lock(&shared.in_flight));
}

unsafe extern "C" fn lock_queue(handle: *mut c_void) {
    // SAFETY: Callback handle as described above.
    unsafe { &*handle.cast::<Shared>() }.acquire();
}

unsafe extern "C" fn unlock_queue(handle: *mut c_void) {
    // SAFETY: Callback handle as described above.
    unsafe { &*handle.cast::<Shared>() }.release();
}

pub(super) fn interface(
    context: &Context,
    proc: vk::PFN_vkGetInstanceProcAddr,
    shared: &Arc<Shared>,
) -> Interface {
    Interface {
        kind: abi::VULKAN,
        version: 5,
        handle: Arc::as_ptr(shared).cast_mut().cast(),
        instance: context.instance().handle(),
        gpu: context.gpu,
        device: context.device.handle(),
        device_proc: context.instance().fp_v1_0().get_device_proc_addr,
        instance_proc: proc,
        queue: context.queue,
        family: context.family,
        set_image,
        get_sync_index,
        get_sync_index_mask,
        set_command_buffers,
        wait_sync_index,
        lock_queue,
        unlock_queue,
        set_signal_semaphore,
    }
}

#[cfg(test)]
mod tests {
    mod native_failures;

    use super::*;
    use ash::vk::Handle;
    use std::ptr;

    #[test]
    fn callbacks_copy_borrowed_handles_and_consume_sync_once() {
        let shared = Arc::new(Shared::default());
        let handle = Arc::as_ptr(&shared).cast_mut().cast();
        let mut image = Image {
            view: vk::ImageView::from_raw(1),
            layout: vk::ImageLayout::GENERAL,
            info: vk::ImageViewCreateInfo::default().image(vk::Image::from_raw(2)),
        };
        let wait = vk::Semaphore::from_raw(3);
        let signal = vk::Semaphore::from_raw(4);
        // SAFETY: Stable handle, live descriptors and arrays. No driver sees
        // the synthetic handles; the test intercepts the resulting frames.
        unsafe {
            assert_eq!(get_sync_index_mask(handle), 7);
            assert_eq!(get_sync_index(handle), 0);
            set_image(handle, &image, 1, &wait, vk::QUEUE_FAMILY_IGNORED);
            set_signal_semaphore(handle, signal);
        }
        image.info.image = vk::Image::null();
        shared
            .refresh(false, |frame| {
                assert_eq!(frame.source.unwrap().image.as_raw(), 2);
                assert_eq!(frame.waits, [wait]);
                assert_eq!(frame.signal, signal);
                Ok(())
            })
            .unwrap();
        shared
            .refresh(false, |frame| {
                assert_eq!(frame.source.unwrap().image.as_raw(), 2);
                assert!(frame.waits.is_empty());
                assert_eq!(frame.signal, vk::Semaphore::null());
                Ok(())
            })
            .unwrap();
        // SAFETY: The descriptor lives through refresh and waits is copied.
        unsafe {
            wait_sync_index(handle);
            assert_eq!(get_sync_index(handle), 2);
            set_signal_semaphore(handle, signal);
            set_image(handle, &image, 1, &wait, 0);
        }
        shared
            .refresh(true, |frame| {
                assert!(frame.source.is_none());
                assert!(frame.waits.is_empty());
                assert_eq!(frame.signal, signal);
                Ok(())
            })
            .unwrap();
        // SAFETY: Live handle; the index wraps only after refresh completion.
        assert_eq!(unsafe { get_sync_index(handle) }, 0);
    }

    #[test]
    fn failed_transfer_setup_preserves_the_pending_frame() {
        let shared = Shared::default();
        let wait = vk::Semaphore::from_raw(3);
        lock(&shared.pending).waits.push(wait);
        assert_eq!(
            shared.refresh_checked::<()>(false, |_| Err("no blit"), |_| unreachable!()),
            Err("no blit")
        );
        assert_eq!(shared.index.load(Ordering::Relaxed), 0);
        shared
            .refresh(false, |frame| {
                assert_eq!(frame.waits, [wait]);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn worker_commands_are_ordered_and_replace_semaphore_waits() {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        std::thread::spawn(move || {
            let handle = Arc::as_ptr(&worker).cast_mut().cast();
            // SAFETY: The Arc keeps the handle live; arrays live through their
            // callbacks and the test never submits these synthetic handles.
            unsafe {
                lock_queue(handle);
                assert!(*lock(&worker.queue_busy));
                unlock_queue(handle);
                set_command_buffers(handle, 0, ptr::null());
                set_command_buffers(handle, 1, &vk::CommandBuffer::from_raw(10));
                set_command_buffers(handle, 1, &vk::CommandBuffer::from_raw(11));
                set_image(handle, ptr::null(), 1, &vk::Semaphore::from_raw(12), 0);
                set_signal_semaphore(handle, vk::Semaphore::from_raw(13));
                set_signal_semaphore(handle, vk::Semaphore::null());
            }
        })
        .join()
        .unwrap();
        shared
            .refresh(false, |frame| {
                assert!(frame.waits.is_empty());
                assert_eq!(frame.signal, vk::Semaphore::null());
                assert_eq!(frame.commands, [10, 11].map(vk::CommandBuffer::from_raw));
                Ok(())
            })
            .unwrap();
        shared
            .refresh(true, |frame| {
                assert!(frame.commands.is_empty());
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn malformed_arrays_fail_before_submission() {
        let shared = Arc::new(Shared::default());
        let handle = Arc::as_ptr(&shared).cast_mut().cast();
        // SAFETY: Negative test: null arrays are rejected without dereference.
        unsafe { set_command_buffers(handle, 1, ptr::null()) };
        assert_eq!(
            shared.refresh(false, |_| unreachable!()),
            Err("invalid Vulkan command buffers")
        );
        assert_eq!(
            shared.refresh(false, |_| Ok(())),
            Err("invalid Vulkan command buffers"),
            "a CPU fallback must not consume a stripped frame"
        );
        // SAFETY: A null semaphore is not a valid wait but is safe to inspect.
        unsafe { set_image(handle, ptr::null(), 1, &vk::Semaphore::null(), 0) };
        assert_eq!(
            shared.refresh(false, |_| unreachable!()),
            Err("invalid Vulkan wait semaphores")
        );
        // SAFETY: Fresh setup after a rejected refresh; no GPU submission.
        unsafe { set_command_buffers(handle, 1, &vk::CommandBuffer::from_raw(14)) };
        shared
            .refresh(false, |frame| {
                assert_eq!(frame.commands, [vk::CommandBuffer::from_raw(14)]);
                assert!(frame.waits.is_empty());
                Ok(())
            })
            .unwrap();
    }
}
