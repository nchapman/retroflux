use super::*;
use ash::vk::Handle;

#[test]
fn rejected_native_submissions_consume_acquisition_exactly_once() {
    let oom = vk::Result::ERROR_OUT_OF_HOST_MEMORY;
    for (recorded, reset_error, submit_error) in [
        (true, Some(oom), None),
        (true, None, Some(oom)),
        (false, None, Some(oom)),
        (false, Some(oom), None),
        (true, None, Some(vk::Result::ERROR_DEVICE_LOST)),
        (true, None, None),
    ] {
        let mut frame = Frame::default();
        let available = vk::Semaphore::from_raw(1);
        let core = vk::CommandBuffer::from_raw(2);
        let signal = vk::Semaphore::from_raw(3);
        frame.waits.push(available);
        frame.signal = signal;
        frame.commands.push(core);
        let done = recorded.then(|| vk::Semaphore::from_raw(4));
        if recorded {
            frame.commands.push(vk::CommandBuffer::from_raw(5));
        }
        let mut accepted = 0;
        let mut retired = false;
        let result = native_submission(
            frame,
            done,
            || reset_error.map_or(Ok(()), Err),
            |frame, finished, fenced| {
                assert_eq!(frame.waits, [available]);
                assert_eq!(frame.signal, signal);
                if fenced {
                    assert_eq!(finished, done);
                    if let Some(error) = submit_error {
                        return Err(error);
                    }
                } else {
                    assert_eq!(frame.commands, [core]);
                    assert_eq!(finished, None);
                }
                accepted += 1;
                Ok(())
            },
            || {
                assert!(!retired);
                retired = true;
                Ok(())
            },
        );
        assert_eq!(
            result,
            if reset_error.is_some() {
                Err("resetting Vulkan fence")
            } else if submit_error.is_some() {
                Err("submitting Vulkan frame")
            } else {
                Ok(())
            }
        );
        let lost = submit_error == Some(vk::Result::ERROR_DEVICE_LOST);
        assert_eq!(accepted, usize::from(!lost));
        assert_eq!(retired, result.is_err() && !lost);
    }
}

#[test]
fn fallback_retries_only_retirement_and_accepts_device_loss() {
    for lost in [true, false] {
        let mut frame = Frame::default();
        frame.waits.push(vk::Semaphore::from_raw(1));
        let mut submitted = false;
        let mut waits = 0;
        let result = native_submission(
            frame,
            None,
            || Err(vk::Result::ERROR_OUT_OF_HOST_MEMORY),
            |_, _, fenced| {
                assert!(!fenced && !submitted);
                submitted = true;
                if lost {
                    Err(vk::Result::ERROR_DEVICE_LOST)
                } else {
                    Ok(())
                }
            },
            || {
                waits += 1;
                if waits == 1 {
                    Err(vk::Result::ERROR_OUT_OF_DEVICE_MEMORY)
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result, Err("resetting Vulkan fence"));
        assert!(submitted);
        assert_eq!(waits, if lost { 0 } else { 2 });
    }
}
