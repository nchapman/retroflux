use super::*;
use ash::vk::Handle;
use std::sync::atomic::AtomicBool;

#[test]
fn failed_presentation_retires_before_owner_or_worker_can_reuse_index() {
    let shared = Shared::default();
    let retired = AtomicBool::new(false);
    let wait = || {
        // SAFETY: Both callbacks are scoped to the live shared state.
        unsafe { wait_sync_index(std::ptr::from_ref(&shared).cast_mut().cast()) };
        assert!(retired.load(Ordering::Acquire));
        assert_eq!(shared.index(), 0);
    };
    std::thread::scope(|scope| {
        let result = shared.refresh(false, |_| {
            scope.spawn(wait);
            finish_refresh(Err("presenting Vulkan swapchain image"), || {
                assert!(shared.in_flight.try_lock().is_err());
                retired.store(true, Ordering::Release);
                Ok(())
            })
        });
        assert_eq!(result, Err("presenting Vulkan swapchain image"));
        wait();
    });
    finish_refresh(Ok(()), || panic!("successful frames stay asynchronous")).unwrap();
}

#[test]
fn acquisition_failure_submits_only_core_work_unless_device_lost() {
    for (error, expected) in [
        (vk::Result::ERROR_OUT_OF_HOST_MEMORY, 1),
        (vk::Result::ERROR_SURFACE_LOST_KHR, 1),
        (vk::Result::ERROR_DEVICE_LOST, 0),
    ] {
        let shared = Shared::default();
        let command = vk::CommandBuffer::from_raw(1);
        let signal = vk::Semaphore::from_raw(2);
        shared.setup().commands.push(command);
        shared.setup().signal = signal;
        let mut submissions = 0;
        let result = shared.refresh(false, |frame| {
            acquired(Err(error.into()), frame, |core| {
                assert_eq!(core.commands, [command]);
                assert_eq!(core.signal, signal);
                assert!(core.waits.is_empty());
                submissions += 1;
                Ok(())
            })?;
            panic!("must not present");
        });
        assert_eq!(result, Err("acquiring Vulkan swapchain image"));
        assert_eq!(submissions, expected);
    }
}

#[test]
fn failed_redraw_has_no_core_work_to_recover() {
    let result = acquired(
        Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY.into()),
        Frame::default(),
        |_| panic!("do not submit an empty recovery frame"),
    );
    assert_eq!(result.err(), Some("acquiring Vulkan swapchain image"));
}
