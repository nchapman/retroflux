#[cfg(target_os = "macos")]
mod negotiation;

use std::ffi::c_char;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use ash::{Device, Instance, vk};

use super::abi::{DeviceContext, DeviceWrapper, Image, InstanceWrapper, NegotiationV1};
use super::*;

#[test]
#[cfg(target_pointer_width = "64")]
fn lp64_header_layouts() {
    use std::mem::{offset_of, size_of};

    assert_eq!(size_of::<NegotiationV1>(), 32);
    assert_eq!(size_of::<Negotiation>(), 48);
    assert_eq!(offset_of!(Negotiation, create_instance), 32);
    assert_eq!(offset_of!(Negotiation, create_device2), 40);
    assert_eq!(size_of::<DeviceContext>(), 48);
    assert_eq!(offset_of!(DeviceContext, family), 24);
    assert_eq!(offset_of!(DeviceContext, presentation_queue), 32);
    assert_eq!(size_of::<Image>(), 96);
    assert_eq!(offset_of!(Image, info), 16);
    assert_eq!(size_of::<Interface>(), 136);
    assert_eq!(offset_of!(Interface, handle), 8);
    assert_eq!(offset_of!(Interface, device_proc), 40);
    assert_eq!(offset_of!(Interface, family), 64);
    assert_eq!(offset_of!(Interface, set_image), 72);
    assert_eq!(offset_of!(Interface, set_command_buffers), 96);
    assert_eq!(offset_of!(Interface, set_signal_semaphore), 128);
}

#[test]
fn only_read_the_known_negotiation_prefix() {
    let mut legacy = NegotiationV1 {
        version: 1,
        ..Default::default()
    };
    let mut future = Negotiation {
        base: NegotiationV1 {
            version: 9,
            ..Default::default()
        },
        create_device2: Some(create_device),
        ..Default::default()
    };
    let mut other = [1_u32, 2];
    // SAFETY: Live C descriptors, including only the two guaranteed fields
    // for an unrelated API. No Vulkan driver is needed for prefix parsing.
    unsafe {
        let v1 = Negotiation::read((&raw mut legacy).cast()).unwrap();
        assert!(v1.create_device2.is_none());
        let v2 = Negotiation::read((&raw mut future).cast()).unwrap();
        assert!(v2.create_device2.is_some());
        assert!(Negotiation::read(other.as_mut_ptr().cast()).is_none());
        assert!(Negotiation::read(ptr::null_mut()).is_none());
    }
}

#[test]
fn no_gpu_releases_core_resources_before_an_instance_raised_to_vulkan_1_1() {
    use std::ffi::CStr;
    use std::sync::Mutex;
    use vk::Handle;

    static EVENTS: Mutex<Vec<&str>> = Mutex::new(Vec::new());

    unsafe extern "C" fn instance(
        _: vk::PFN_vkGetInstanceProcAddr,
        app: *const vk::ApplicationInfo<'_>,
        _: InstanceWrapper,
        _: *mut c_void,
    ) -> vk::Instance {
        // SAFETY: The host lends its description, raised from the core's 1.0.
        let raised = unsafe { (*app).api_version } == vk::API_VERSION_1_1;
        let event = if raised { "create 1.1" } else { "create other" };
        EVENTS.lock().unwrap().push(event);
        vk::Instance::from_raw(1)
    }
    unsafe extern "C" fn cleanup() {
        EVENTS.lock().unwrap().push("cleanup");
    }
    unsafe extern "system" fn version(version: *mut u32) -> vk::Result {
        // SAFETY: Vulkan supplies a writable version.
        unsafe { version.write(vk::API_VERSION_1_3) };
        vk::Result::SUCCESS
    }
    unsafe extern "system" fn enumerate(
        _: vk::Instance,
        count: *mut u32,
        _: *mut vk::PhysicalDevice,
    ) -> vk::Result {
        // SAFETY: Vulkan supplies a writable count for both enumeration calls.
        unsafe { count.write(0) };
        vk::Result::SUCCESS
    }
    unsafe extern "system" fn release(_: vk::Instance, _: *const vk::AllocationCallbacks<'_>) {
        EVENTS.lock().unwrap().push("release");
    }
    unsafe extern "system" fn lookup(
        handle: vk::Instance,
        name: *const c_char,
    ) -> vk::PFN_vkVoidFunction {
        // SAFETY: Ash asks for NUL-terminated names. Erase only the matching
        // Vulkan function types; no synthetic handle ever reaches a driver.
        unsafe {
            match CStr::from_ptr(name).to_bytes() {
                b"vkEnumerateInstanceVersion" => std::mem::transmute::<
                    vk::PFN_vkEnumerateInstanceVersion,
                    vk::PFN_vkVoidFunction,
                >(version),
                _ if handle == vk::Instance::null() => None,
                b"vkEnumeratePhysicalDevices" => std::mem::transmute::<
                    vk::PFN_vkEnumeratePhysicalDevices,
                    vk::PFN_vkVoidFunction,
                >(enumerate),
                b"vkDestroyInstance" => std::mem::transmute::<
                    vk::PFN_vkDestroyInstance,
                    vk::PFN_vkVoidFunction,
                >(release),
                _ => None,
            }
        }
    }

    // SAFETY: The core supplies the instance; the only Vulkan calls before
    // selection fails are the static enumeration and destruction functions.
    let entry = unsafe {
        Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: lookup,
        })
    };
    let hooks = Negotiation {
        base: NegotiationV1 {
            version: 2,
            application: Some(application),
            destroy_device: Some(cleanup),
            ..Default::default()
        },
        create_instance: Some(instance),
        ..Default::default()
    };
    let error = Context::new(&entry, hooks, false)
        .err()
        .expect("no physical devices");
    assert!(error.contains("no Vulkan graphics and compute queue"));
    assert_eq!(
        *EVENTS.lock().unwrap(),
        ["create 1.1", "cleanup", "release"]
    );
}

// A small, opt-in Vulkan producer. Never load an external core or content.
static CALLS: AtomicU32 = AtomicU32::new(0);

unsafe extern "C" fn application() -> *const vk::ApplicationInfo<'static> {
    static APP: LazyLock<vk::ApplicationInfo<'static>> = LazyLock::new(|| {
        vk::ApplicationInfo::default()
            .application_name(c"test")
            .api_version(vk::API_VERSION_1_0)
    });
    &*APP
}

unsafe extern "C" fn create_instance(
    _: vk::PFN_vkGetInstanceProcAddr,
    app: *const vk::ApplicationInfo<'_>,
    wrapper: InstanceWrapper,
    opaque: *mut c_void,
) -> vk::Instance {
    CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: app is our static descriptor. Pass the supplied context straight back.
    unsafe {
        wrapper(
            opaque,
            &vk::InstanceCreateInfo::default().application_info(&*app),
        )
    }
}

#[cfg(target_os = "macos")]
const LEGACY_EXTENSIONS: &[&std::ffi::CStr] = &[
    ash::khr::portability_subset::NAME,
    #[cfg(feature = "gpu")]
    ash::ext::metal_objects::NAME,
];
#[cfg(all(target_os = "linux", feature = "gpu"))]
const LEGACY_EXTENSIONS: &[&std::ffi::CStr] = &[
    ash::khr::external_memory_fd::NAME,
    ash::khr::external_semaphore_fd::NAME,
];
#[cfg(any(target_os = "macos", feature = "gpu"))]
static LEGACY_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe extern "C" fn decline_device(
    _: *mut DeviceContext,
    _: vk::Instance,
    _: vk::PhysicalDevice,
    _: vk::SurfaceKHR,
    _: vk::PFN_vkGetInstanceProcAddr,
    _extensions: *const *const c_char,
    _count: u32,
    _: *const *const c_char,
    _: u32,
    _: *const vk::PhysicalDeviceFeatures,
) -> bool {
    #[cfg(any(target_os = "macos", feature = "gpu"))]
    if _count as usize == LEGACY_EXTENSIONS.len() {
        // SAFETY: The callback lends a nonempty list of valid extension names.
        let names = unsafe { std::slice::from_raw_parts(_extensions, _count as usize) };
        LEGACY_REQUESTED.store(
            LEGACY_EXTENSIONS.iter().all(|required| {
                names.iter().any(|&name| {
                    // SAFETY: Each extension name is NUL-terminated.
                    unsafe { std::ffi::CStr::from_ptr(name) == *required }
                })
            }),
            Ordering::Relaxed,
        );
    }
    CALLS.fetch_add(1000, Ordering::Relaxed);
    false
}

unsafe extern "C" fn create_device(
    out: *mut DeviceContext,
    instance: vk::Instance,
    gpu: vk::PhysicalDevice,
    surface: vk::SurfaceKHR,
    get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    wrapper: DeviceWrapper,
    opaque: *mut c_void,
) -> bool {
    if surface == vk::SurfaceKHR::null() {
        CALLS.fetch_add(10, Ordering::Relaxed);
    }
    if gpu != vk::PhysicalDevice::null() {
        return false; // Exercise fallback to core selection.
    }
    // SAFETY: The frontend lends the instance for negotiation. Request queue
    // zero on a usable family and transfer ownership back through out.
    unsafe {
        let instance = Instance::load(
            &ash::StaticFn {
                get_instance_proc_addr,
            },
            instance,
        );
        for gpu in instance.enumerate_physical_devices().unwrap_or_default() {
            let families = instance.get_physical_device_queue_family_properties(gpu);
            let Some(family) = families.iter().position(|f| {
                f.queue_flags
                    .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
            }) else {
                continue;
            };
            let family = family as u32;
            let queues = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(family)
                .queue_priorities(&[1.0])];
            let device = wrapper(
                gpu,
                opaque,
                &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
            );
            if device == vk::Device::null() {
                return false;
            }
            let queue = Device::load(instance.fp_v1_0(), device).get_device_queue(family, 0);
            out.write(DeviceContext {
                gpu,
                device,
                queue,
                family,
                presentation_queue: queue,
                presentation_family: family,
            });
            return true;
        }
    }
    false
}

#[test]
fn negotiation_can_precede_hardware_selection() {
    use crate::loader::{Directories, environment::Environment};
    use retroflux_libretro_sys::*;
    let mut env = Environment::new(
        Directories {
            system: ".".into(),
            save: ".".into(),
        },
        Default::default(),
    )
    .unwrap();
    env.loading = true;
    let mut hooks = Negotiation::default();
    hooks.base.application = Some(application);
    let data = (&raw mut hooks).cast();
    // SAFETY: Both calls borrow the same live Vulkan descriptor. GET writes
    // the supported version and the core offers the matching prefix.
    unsafe {
        assert!(env.command(
            None,
            false,
            RETRO_ENVIRONMENT_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT,
            data
        ));
        assert_eq!(hooks.base.version, 2);
        assert!(env.command(
            None,
            false,
            RETRO_ENVIRONMENT_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE,
            data
        ));
        assert!(env.negotiation.base.application.is_some());
        env.loading = false;
        assert!(!env.command(
            None,
            false,
            RETRO_ENVIRONMENT_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE,
            data
        ));
    }
}

unsafe extern "C" fn destroy() {
    CALLS.fetch_add(100, Ordering::Relaxed);
}

#[test]
#[ignore = "requires a Vulkan device; serialize with flock /tmp/retroflux-gpu.lock"]
fn vulkan_negotiation_and_gpu_round_trip() {
    let mut backend = Vulkan::new().unwrap();
    let mut table = ptr::null::<Interface>();
    let mut legacy = NegotiationV1 {
        version: 1,
        create_device: Some(decline_device),
        destroy_device: Some(destroy),
        ..Default::default()
    };
    // SAFETY: The output slot and descriptor are live and match the ABI.
    unsafe {
        assert!(!backend.interface((&raw mut table).cast()));
        backend
            .prepare(Negotiation::read((&raw mut legacy).cast()).unwrap())
            .unwrap();
    }
    #[cfg(any(target_os = "macos", feature = "gpu"))]
    {
        let ctx = &backend.active.as_ref().unwrap().context;
        // SAFETY: Query the live device chosen by the frontend.
        let available = unsafe {
            ctx.instance()
                .enumerate_device_extension_properties(ctx.gpu)
        }
        .unwrap();
        if LEGACY_EXTENSIONS.iter().all(|&name| {
            available
                .iter()
                .any(|e| e.extension_name_as_c_str() == Ok(name))
        }) {
            assert!(LEGACY_REQUESTED.load(Ordering::Relaxed));
        }
    }
    drop(backend);
    assert_eq!(CALLS.swap(0, Ordering::Relaxed), 1000);

    let mut backend = Vulkan::new().unwrap();
    let mut missing_app = Negotiation::default();
    missing_app.base.version = 2;
    assert!(backend.prepare(missing_app).is_err());
    assert!(backend.read(1, 1, &mut Vec::new()).is_err());
    let hooks = Negotiation {
        base: NegotiationV1 {
            version: 2,
            application: Some(application),
            ..legacy
        },
        create_instance: Some(create_instance),
        create_device2: Some(create_device),
    };
    backend.prepare(hooks).unwrap();
    assert_eq!(CALLS.load(Ordering::Relaxed), 21);
    // SAFETY: The output points into the live backend. No re-negotiation or
    // repeated preparation is allowed to invalidate the interface.
    unsafe {
        assert!(backend.interface((&raw mut table).cast()));
        assert!(backend.prepare(hooks).is_err());
        assert_eq!(((*table).kind, (*table).version), (0, 5));
        round_trip(&backend, &*table, false);
    }
    drop(backend);
    assert_eq!(CALLS.load(Ordering::Relaxed), 121);
}

// Models a v1 core which uses the supplied dispatch but neglects to
// propagate the requested sharing extensions to vkCreateDevice.
#[cfg(feature = "gpu")]
unsafe extern "C" fn legacy_device(
    out: *mut DeviceContext,
    handle: vk::Instance,
    gpu: vk::PhysicalDevice,
    _: vk::SurfaceKHR,
    get_instance_proc_addr: vk::PFN_vkGetInstanceProcAddr,
    _: *const *const c_char,
    _: u32,
    _: *const *const c_char,
    _: u32,
    _: *const vk::PhysicalDeviceFeatures,
) -> bool {
    // SAFETY: Use the instance and selected GPU from the live callback;
    // transfer device ownership and the requested queue back to the frontend.
    unsafe {
        let instance = Instance::load(
            &ash::StaticFn {
                get_instance_proc_addr,
            },
            handle,
        );
        let Some(family) = instance
            .get_physical_device_queue_family_properties(gpu)
            .iter()
            .position(|p| {
                p.queue_flags
                    .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
            })
        else {
            return false;
        };
        let family = family as u32;
        let queues = [vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&[1.0])];
        let Ok(device) = instance.create_device(
            gpu,
            &vk::DeviceCreateInfo::default().queue_create_infos(&queues),
            None,
        ) else {
            return false;
        };
        out.write(DeviceContext {
            gpu,
            device: device.handle(),
            queue: device.get_device_queue(family, 0),
            family,
            presentation_queue: device.get_device_queue(family, 0),
            presentation_family: family,
        });
    }
    true
}

#[cfg(feature = "gpu")]
#[test]
#[ignore = "requires Vulkan sharing with the display GPU"]
fn legacy_vulkan_mailbox() {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
    let mut backend = Vulkan::new().unwrap();
    let mut hooks = Negotiation::default();
    hooks.base.version = 1;
    hooks.base.create_device = Some(legacy_device);
    backend.prepare(hooks).unwrap();
    backend
        .connect(
            retroflux_gpu::Output::new(device, queue, wgpu::TextureFormat::Rgba8Unorm).unwrap(),
        )
        .unwrap();
    assert!(backend.render(0, 1, false).is_err());
    assert!(
        backend
            .output
            .borrow_mut()
            .render(None, 1, 1, false)
            .is_err()
    );
    round_trip(&backend, &backend.active.as_ref().unwrap().interface, true);
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
pub(in crate::loader) fn wayland_frame(
    version: u32,
    window: &winit::window::Window,
    target: &crate::NativeWindow,
) {
    let suspended = target.suspended.get();
    let mut backend = Vulkan::new().unwrap();
    backend.set_native(target.clone());
    let mut hooks = Negotiation::default();
    hooks.base.version = version;
    if version == 1 {
        hooks.base.create_device = Some(legacy_device);
    } else {
        hooks.base.application = Some(application);
        hooks.create_device2 = Some(create_device);
    }
    backend.prepare(hooks).unwrap();
    let session = backend.active.as_ref().unwrap();
    assert_ne!(session.context.surface(), vk::SurfaceKHR::null());
    bench::with_image(
        &backend,
        8,
        6,
        vk::Format::R8G8B8A8_UNORM,
        vk::ImageUsageFlags::empty(),
        |_| {
            bench::FENCE_WAIT.set(None);
            backend.present_native(8, 6, false).unwrap();
            // Without a present semaphore, core-only submissions retire
            // immediately rather than waiting for reuse of the sync index.
            assert_eq!(bench::FENCE_WAIT.get().is_some(), suspended);
            if suspended {
                backend.redraw_native().unwrap();
                assert_eq!(target.take_feedback().draws, 0);
                let retained = backend.capture_native().unwrap().unwrap();
                target.suspended.set(false);
                backend.redraw_native().unwrap();
                assert_eq!(backend.capture_native().unwrap().unwrap(), retained);
            }
            assert_eq!(target.take_feedback().draws, 1);
            bench::FENCE_WAIT.set(None);
            backend.repeat().unwrap();
            assert!(bench::FENCE_WAIT.get().is_none());
            backend.repeat().unwrap();
            assert_eq!(bench::FENCE_WAIT.get().is_some(), !suspended);
            assert_eq!(target.take_feedback().draws, 0);
            let old = target.drawable_size().unwrap();
            // winit 0.30 Wayland applies this request synchronously.
            let applied = window
                .request_inner_size(winit::dpi::LogicalSize::new(480, 270))
                .expect("expected synchronous Wayland resize");
            let new = target.drawable_size().unwrap();
            assert_eq!(new, (applied.width, applied.height));
            assert_ne!(new, old);
            // A paused menu redraw must use the retained game, not the
            // next core sync slot. Neither effects nor UI enter previews.
            let before = backend.capture_native().unwrap().unwrap();
            let slot = session.shared.index();
            let presenter = session.native.as_ref().unwrap();
            // Both initial and rebuilt chains go stale. Defer without
            // advancing the core slot or losing the retained preview.
            presenter
                .borrow_mut()
                .acquire_errors
                .extend([vk::Result::ERROR_OUT_OF_DATE_KHR; 4]);
            for left in [2, 0] {
                backend.redraw_native().unwrap();
                assert_eq!(presenter.borrow().acquire_errors.len(), left);
                assert_eq!(target.take_feedback().draws, 0);
                assert_eq!(session.shared.index(), slot);
                assert_eq!(backend.capture_native().unwrap().unwrap(), before);
            }
            // Lose the surface, not just the chain, during a one-shot redraw.
            presenter
                .borrow_mut()
                .acquire_errors
                .push_back(vk::Result::ERROR_SURFACE_LOST_KHR);
            backend.redraw_native().unwrap();
            assert_eq!(target.take_feedback().draws, 1);
            assert_eq!(session.shared.index(), slot);
            assert_eq!(backend.capture_native().unwrap().unwrap(), before);
            target.update(
                retroflux_video::Scale::Integer,
                crate::NativeComposition {
                    effects: Arc::from([include_str!(
                        "../../../../../examples/shaders/scanlines.wgsl"
                    )
                    .to_owned()]),
                    overlay: Some(Arc::new(
                        crate::NativeOverlay::new((1, 2, 4, 4), vec![128; 64]).unwrap(),
                    )),
                },
            );
            backend.redraw_native().unwrap();
            assert_eq!(target.take_feedback().draws, 1);
            assert_eq!(session.shared.index(), slot);
            assert_eq!(backend.capture_native().unwrap().unwrap(), before);
            let mut bad = target.composition();
            bad.effects = Arc::from(["invalid WGSL".into()]);
            target.update(retroflux_video::Scale::Integer, bad);
            backend.redraw_native().unwrap();
            let activity = target.take_feedback();
            assert_eq!(activity.draws, 1);
            assert!(activity.effect_unavailable);
            assert!(target.composition().effects.is_empty());
            assert!(target.composition().overlay.is_some());
            assert_eq!(session.shared.index(), slot);
            assert_eq!(backend.capture_native().unwrap().unwrap(), before);
            backend.drain().unwrap();
            backend.invalidate_native();
            backend.redraw_native().unwrap();
            assert_eq!(target.take_feedback().draws, 1);
            assert_eq!(session.shared.index(), slot);
            assert!(backend.capture_native().unwrap().is_none());
            // A missed fresh frame must still normalize once. A null frame
            // then presents it without replaying the source's commands.
            presenter
                .borrow_mut()
                .acquire_errors
                .extend([vk::Result::ERROR_OUT_OF_DATE_KHR; 2]);
            backend.present_native(8, 6, true).unwrap();
            assert_eq!(target.take_feedback().draws, 0);
            let retained = backend.capture_native().unwrap().unwrap();
            target.set_rotation(1);
            backend.repeat().unwrap();
            assert_eq!(target.take_feedback().draws, 1);
            assert!(!target.sync_layout(1), "retry already drew the new layout");
            assert_eq!(backend.capture_native().unwrap().unwrap(), retained);

            // An ordinary duplicate doesn't swap. Step-end must still paint
            // the new rotation from the retained image exactly once.
            target.set_rotation(2);
            backend.repeat().unwrap();
            assert_eq!(target.take_feedback().draws, 0);
            assert!(target.sync_layout(2));
            backend.redraw_native().unwrap();
            assert_eq!(target.take_feedback().draws, 1);
            assert!(!target.sync_layout(2));
        },
    );
}

fn round_trip(backend: &Vulkan, api: &Interface, _external: bool) {
    let ctx = &backend.active.as_ref().unwrap().context;
    let device = &ctx.device;
    let format = vk::Format::R8G8B8A8_UNORM;
    let extent = vk::Extent3D {
        width: 2,
        height: 1,
        depth: 1,
    };
    let info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(extent)
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .flags(vk::ImageCreateFlags::MUTABLE_FORMAT)
        .usage(
            vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::SAMPLED,
        );
    // SAFETY: This producer owns the image, pool and semaphores on the live
    // device. All work is on the negotiated queue and complete before teardown.
    unsafe {
        let image = device.create_image(&info, None).unwrap();
        let req = device.get_image_memory_requirements(image);
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(req.memory_type_bits.trailing_zeros());
        let memory = device.allocate_memory(&alloc, None).unwrap();
        device.bind_image_memory(image, memory, 0).unwrap();
        let range = vk::ImageSubresourceRange::default()
            .aspect_mask(vk::ImageAspectFlags::COLOR)
            .level_count(1)
            .layer_count(1);
        let info = vk::ImageViewCreateInfo::default()
            .image(image)
            .format(format)
            .view_type(vk::ImageViewType::TYPE_2D)
            .subresource_range(range);
        let view = device.create_image_view(&info, None).unwrap();
        let pool = device
            .create_command_pool(
                &vk::CommandPoolCreateInfo::default().queue_family_index(api.family),
                None,
            )
            .unwrap();
        let command = device
            .allocate_command_buffers(
                &vk::CommandBufferAllocateInfo::default()
                    .command_pool(pool)
                    .command_buffer_count(1),
            )
            .unwrap()[0];
        device
            .begin_command_buffer(command, &vk::CommandBufferBeginInfo::default())
            .unwrap();
        let layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
        let barrier = vk::ImageMemoryBarrier::default()
            .image(image)
            .subresource_range(range)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier
                .new_layout(vk::ImageLayout::GENERAL)
                .dst_access_mask(vk::AccessFlags::TRANSFER_WRITE)],
        );
        device.cmd_clear_color_image(
            command,
            image,
            vk::ImageLayout::GENERAL,
            &vk::ClearColorValue {
                float32: [1.0, 0.5, 0.0, 0.0],
            },
            &[range],
        );
        device.cmd_pipeline_barrier(
            command,
            vk::PipelineStageFlags::TRANSFER,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(layout)
                .src_access_mask(vk::AccessFlags::TRANSFER_WRITE)
                .dst_access_mask(vk::AccessFlags::SHADER_READ)],
        );
        device.end_command_buffer(command).unwrap();
        let descriptor = Image { view, layout, info };
        let signal = device
            .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
            .unwrap();
        let mut pixels = Vec::new();
        (api.set_command_buffers)(api.handle, 1, &command);
        (api.set_image)(api.handle, &descriptor, 0, ptr::null(), api.family);
        // A count-only frame still executes the command buffer and advances
        // the sync index. Reusing the image must not resubmit those commands.
        let before = (api.get_sync_index)(api.handle);
        backend.finish(1, 1, None).unwrap();
        assert_ne!((api.get_sync_index)(api.handle), before);
        backend.read(1, 1, &mut pixels).unwrap();
        assert_eq!(pixels, 0xffff8000_u32.to_ne_bytes());
        (api.set_signal_semaphore)(api.handle, signal);
        backend.repeat().unwrap();
        (api.set_image)(
            api.handle,
            &descriptor,
            1,
            &signal,
            vk::QUEUE_FAMILY_IGNORED,
        );
        backend.read(2, 1, &mut pixels).unwrap();
        assert_eq!(pixels, 0xffff8000_u32.to_ne_bytes().repeat(2));
        backend.read(2, 1, &mut pixels).unwrap();

        // A mutable image may be presented through a different view on
        // each refresh. Preserve the encoded midtone and honor the view.
        let swapped_info = info.format(vk::Format::R8G8B8A8_SRGB).components(
            vk::ComponentMapping::default()
                .r(vk::ComponentSwizzle::B)
                .b(vk::ComponentSwizzle::R),
        );
        let swapped = Image {
            view: device.create_image_view(&swapped_info, None).unwrap(),
            layout,
            info: swapped_info,
        };
        (api.set_image)(api.handle, &swapped, 0, ptr::null(), api.family);
        backend.read(2, 1, &mut pixels).unwrap();
        assert_eq!(pixels, 0xff0080ff_u32.to_ne_bytes().repeat(2));
        (api.set_image)(api.handle, &descriptor, 0, ptr::null(), api.family);

        #[cfg(feature = "gpu")]
        if _external {
            for width in [2, 2, 2, 1] {
                let frame = backend.render(width, 1, false).unwrap().unwrap();
                assert_eq!(
                    frame.pixels().unwrap(),
                    [255, 128, 0, 255].repeat(width as usize)
                );
                (api.set_image)(api.handle, &swapped, 0, ptr::null(), api.family);
                let other = backend.render(width, 1, false).unwrap().unwrap();
                assert_eq!(
                    other.pixels().unwrap(),
                    [0, 128, 255, 255].repeat(width as usize)
                );
                (api.set_image)(api.handle, &descriptor, 0, ptr::null(), api.family);
            }
        }

        // A rejected descriptor must not trigger a transfer, nor strand the
        // next submission waiting on the core's requested completion signal.
        let bad = Image {
            view,
            layout,
            info: info.format(vk::Format::UNDEFINED),
        };
        (api.set_image)(api.handle, &bad, 0, ptr::null(), api.family);
        #[cfg(feature = "gpu")]
        if _external {
            // Pre-submit validation must leave the source available for CPU fallback.
            assert!(backend.render(2, 1, false).is_err());
        }
        (api.set_signal_semaphore)(api.handle, signal);
        assert_eq!(
            backend.read(2, 1, &mut pixels),
            Err("unsupported Vulkan image format")
        );
        (api.set_image)(api.handle, &descriptor, 1, &signal, api.family);
        backend.read(2, 1, &mut pixels).unwrap();
        #[cfg(all(target_os = "macos", feature = "gpu"))]
        if _external {
            // Reconnect after the rejected descriptor and pin every display
            // lease. Backpressure must not consume the next core submission.
            let instance = wgpu::Instance::default();
            let adapter =
                pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
            let (device, queue) =
                retroflux_gpu::open_device(&adapter, &Default::default()).unwrap();
            backend
                .output
                .borrow_mut()
                .connect(
                    retroflux_gpu::Output::new(device, queue, wgpu::TextureFormat::Rgba8Unorm)
                        .unwrap(),
                )
                .unwrap();
            let held: Vec<_> = (0..5)
                .map(|_| backend.render(2, 1, false).unwrap().unwrap())
                .collect();
            let before = (api.get_sync_index)(api.handle);
            assert!(backend.render(2, 1, false).is_err());
            assert_eq!((api.get_sync_index)(api.handle), before);
            backend.read(2, 1, &mut pixels).unwrap();
            assert_eq!(pixels, 0xffff8000_u32.to_ne_bytes().repeat(2));
            assert_eq!(held[0].pixels().unwrap(), [255, 128, 0, 255].repeat(2));
        }
        (api.wait_sync_index)(api.handle);
        device.destroy_semaphore(signal, None);
        device.destroy_command_pool(pool, None);
        device.destroy_image_view(swapped.view, None);
        device.destroy_image_view(view, None);
        device.destroy_image(image, None);
        device.free_memory(memory, None);
    }
}

#[cfg(all(target_os = "linux", feature = "gpu"))]
#[test]
fn handheld_negotiates_host_extensions_skips_software_and_never_retries_offscreen() {
    use crate::HandheldSurface;
    use ash::{khr, vk::Handle};
    use std::ffi::{CStr, CString};

    struct Display;
    // SAFETY: No native resources; reject creation before any surface is returned.
    unsafe impl HandheldSurface for Display {
        fn extensions(&self) -> Vec<CString> {
            vec![khr::surface::NAME.into(), khr::display::NAME.into()]
        }
        fn size(&self) -> (u32, u32) {
            (640, 480)
        }
        unsafe fn create(
            &self,
            _: &Entry,
            _: &Instance,
            gpu: vk::PhysicalDevice,
        ) -> Result<vk::SurfaceKHR, String> {
            assert_eq!(gpu.as_raw(), 3);
            Err("no display plane".into())
        }
    }

    unsafe extern "system" fn create(
        info: *const vk::InstanceCreateInfo<'_>,
        _: *const vk::AllocationCallbacks<'_>,
        instance: *mut vk::Instance,
    ) -> vk::Result {
        // SAFETY: The loader lends a live creation descriptor and output slot.
        unsafe {
            if (*info).enabled_extension_count != 2
                || Display.extensions().iter().enumerate().any(|(i, name)| {
                    CStr::from_ptr(*(*info).pp_enabled_extension_names.add(i)) != name.as_c_str()
                })
            {
                return vk::Result::ERROR_EXTENSION_NOT_PRESENT;
            }
            instance.write(vk::Instance::from_raw(1));
        }
        vk::Result::SUCCESS
    }
    unsafe extern "system" fn enumerate(
        _: vk::Instance,
        count: *mut u32,
        devices: *mut vk::PhysicalDevice,
    ) -> vk::Result {
        // SAFETY: Ash requests the count first, then allocates three slots.
        unsafe {
            count.write(3);
            if !devices.is_null() {
                devices.write(vk::PhysicalDevice::from_raw(1));
                devices.add(1).write(vk::PhysicalDevice::from_raw(2));
                devices.add(2).write(vk::PhysicalDevice::from_raw(3));
            }
        }
        vk::Result::SUCCESS
    }
    unsafe extern "system" fn properties(
        gpu: vk::PhysicalDevice,
        out: *mut vk::PhysicalDeviceProperties,
    ) {
        let properties = vk::PhysicalDeviceProperties::default()
            .device_type(if gpu.as_raw() == 1 {
                vk::PhysicalDeviceType::CPU
            } else {
                vk::PhysicalDeviceType::INTEGRATED_GPU
            })
            .device_name(if gpu.as_raw() == 2 {
                c"Mesa LLVMpipe"
            } else {
                c"GPU"
            })
            .unwrap();
        // SAFETY: Ash provides writable storage for one physical device.
        unsafe { out.write(properties) };
    }
    unsafe extern "system" fn release(_: vk::Instance, _: *const vk::AllocationCallbacks<'_>) {}
    unsafe extern "system" fn lookup(
        _: vk::Instance,
        name: *const c_char,
    ) -> vk::PFN_vkVoidFunction {
        // SAFETY: Ash supplies Vulkan names; erase only matching Vulkan ABIs.
        unsafe {
            match CStr::from_ptr(name).to_bytes() {
                b"vkCreateInstance" => {
                    std::mem::transmute::<vk::PFN_vkCreateInstance, vk::PFN_vkVoidFunction>(create)
                }
                b"vkEnumeratePhysicalDevices" => std::mem::transmute::<
                    vk::PFN_vkEnumeratePhysicalDevices,
                    vk::PFN_vkVoidFunction,
                >(enumerate),
                b"vkGetPhysicalDeviceProperties" => std::mem::transmute::<
                    vk::PFN_vkGetPhysicalDeviceProperties,
                    vk::PFN_vkVoidFunction,
                >(properties),
                b"vkDestroyInstance" => std::mem::transmute::<
                    vk::PFN_vkDestroyInstance,
                    vk::PFN_vkVoidFunction,
                >(release),
                _ => None,
            }
        }
    }
    // SAFETY: Static stubs cover the entire path up to failed surface creation.
    static STUB: LazyLock<Entry> = LazyLock::new(|| unsafe {
        Entry::from_static_fn(ash::StaticFn {
            get_instance_proc_addr: lookup,
        })
    });
    let window = crate::NativeWindow::handheld(Arc::new(Display));
    assert_eq!(window.drawable_size(), Some((640, 480)));
    assert!(window.handles().is_err());
    assert!(
        Context::preflight(&STUB, &window)
            .unwrap_err()
            .contains("no display plane")
    );
    let mut backend = Vulkan {
        reject_software: false,
        entry: &STUB,
        output: RefCell::default(),
        window: Some(window),
        active: None,
    };
    let error = backend.prepare(Negotiation::default()).unwrap_err();
    assert!(error.contains("no display plane"), "{error}");
    assert!(backend.presents_natively());
}

#[cfg(target_os = "macos")]
#[test]
fn bundled_runtime_follows_the_host_not_a_loose_executable() {
    use std::path::Path;

    let app = Path::new("/Applications/My Host.app/Contents");
    assert_eq!(
        super::bundled_moltenvk(&app.join("MacOS/host")),
        Some(app.join("Frameworks/libMoltenVK.dylib"))
    );
    for loose in [
        "/opt/bin/host",
        "/tmp/Contents/MacOS/host",
        "/tmp/Test.app/bin/host",
    ] {
        assert_eq!(super::bundled_moltenvk(Path::new(loose)), None);
    }
}
