# Vulkan surface recovery (P13, C3)

**Retry presentation, not emulation.** A lost surface can be replaced on the
same device. A lost device ends the session. Neither case permits replaying
core commands, semaphore waits, device negotiation or a game step.

This is frontend policy, not a libretro requirement. At [RetroArch 1.22.2,
`vulkan_common.c:1868–1902`](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1868-L1902),
out-of-date acquisition destroys the chain and loops, sleeping 10 ms after
repeated failures. Surface loss goes through the invalid-swapchain path.
Retroflux returns control to the event loop rather than sleeping inside an
unbounded retry. See also the [later upstream comparison](clean-room.md#handheld-vulkan-presentation).

## One decision, different operations

[Surface recovery](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-frame/src/surface.rs) takes classified
results. The [native presenter](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/native.rs),
[SDL/direct panel](../apps/retroflux-handheld/src/vulkan/swapchain.rs) and
[wgpu window](../crates/retroflux-video/src/presenter.rs) own their handles,
queue synchronization and recreation. The core and SDK need no WSI callbacks.
Headless playback, Lab capture and offscreen SDK rendering have no window to
recreate. GL context loss is a different protocol.

- A zero drawable defers display. Timeout, not-ready or occlusion at acquire
  skips the draw without immediately polling again.
- Out-of-date requests a new chain/configuration. Surface loss requests a
  replacement, validated against the original queue or adapter and format.
  Allow **two attempts per acquisition**, leaving further work for a later
  draw. Allow **one surface replacement between successful presentations**;
  acquiring an image is not enough to rearm it. A second loss, incompatible
  replacement, validation failure, device loss or unknown error is fatal.
  wgpu needs a retained window and display handle to recreate the surface;
  other target types fail closed on loss. Its `Queue::present` has no result,
  so recovery observes acquisition status and the device-loss callback.
- A suboptimal image is usable. Rebuild once per run of suboptimal pairs;
  native fixed panels wait for resize or invalidation instead. A missed static
  UI draw may schedule one follow-up until a successful draw. Native UI can
  also retry one invalidated *present* immediately in its separate redraw slot.
  Incoming frames, user actions and restoration events remain independent.
- Select a software publication only after acquisition. Native Vulkan still
  submits and normalizes a fresh image on a recoverable miss. Only a successful
  swap counts as displayed. A repeat can redraw the retained scene on Wayland
  as well as handheld; it never resubmits the original core frame. Paused
  redraws do not advance the core sync index. Effects and UI are not baked
  into the retained preview.

## What is and is not bounded

Native image acquisition requests 4 ms for gameplay and 50 ms for a redraw.
The handheld library compositor requests 50 ms for previous-submission polling
and 50 ms per acquisition. These are per-call limits, not frame deadlines.
A handheld acquisition abandoned before submission needs a wait-only queue
submission to consume its signal; the fence wait gets two 2.5 s attempts, not
two submissions. Device idle alone cannot consume that pending signal.

For native libretro presentation, a failed acquisition does not cancel
[core commands or reuse signals](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/libretro-common/include/libretro_vulkan.h#L443-L490).
Submit that work without presenting unless the device was lost. If acquisition
succeeded but submission was rejected, the recovery submission also consumes
the acquisition signal. Never submit an accepted wait twice. A failed refresh
keeps the current sync index, so retire its work before returning it to the core.

The [native slot fence](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/readback.rs)
uses `u64::MAX`. It guards command pools, retained images and the next core
slot, **not** the presentation engine's wait on a finished semaphore. Drain
the presentation queue before destroying the chain, and the device before
final cleanup. Like [upstream before recreation](https://github.com/libretro/RetroArch/blob/69a4f0ea1e8aaf442ae4858f2e7f2b31a1776576/gfx/common/vulkan_common.c#L1964-L1973),
`vkQueueWaitIdle` and `vkDeviceWaitIdle` have **no timeout**. wgpu surface
configuration can also wait for idle. A wedged driver can stall resize or
shutdown indefinitely. Bounding retries does not bound a call that never
returns. Timing out a helper thread would leave it racing destruction of
borrowed core, queue and window resources.

`DEVICE_LOST` permits destruction, never reuse. The [context](https://github.com/nchapman/retroflux-sdk/blob/a7e2fc831ae4b403a60b07164bc4ec9a03ab8a55/crates/retroflux-libretro/src/loader/vulkan/context.rs)
invokes negotiated cleanup once before destroying device and instance.
Negotiation and cleanup run on the session callback route, including cleanup
after partial initialization. An inconclusive idle error gets one retry, also
before releasing offscreen SDK render targets. Failed submission waits use queue
idle or a signaled fence as independent completion evidence. If retirement
still cannot be established, abort rather than unwind through live GPU objects.
A finite shutdown guarantee would need stronger platform retirement evidence
or isolation of the entire device and core lifetime, not just a shorter wait.

## Verification boundaries

Scripted WSI results exercise retry counts, retained software pixels and fatal
errors without a display. Fake Vulkan dispatch tests actual context destruction
order on device loss, not a physical GPU reset. The ignored Wayland test
`native_wayland_negotiation_resize_and_duplicate_retirement` injects repeated
acquisition failures around real resize, capture, repeat and redraw. The SDL
probe `vulkan_composes_and_presents_retained_video` replaces a real surface.
Neither simulates a permanently stalled driver. Run the [presentation gate](hardware-bench.md#presentation-gate)
on Linux before claiming hardware coverage.
