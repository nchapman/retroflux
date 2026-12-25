/* Synthetic Vulkan fixture. Build with -DWIDTH=640 -DHEIGHT=480, for example.
 * RetroArch 69a4f0e gfx/drivers/vulkan.c batches core commands before its own;
 * the libretro Vulkan v5 interface defines the synchronization contract. */
#ifdef __APPLE__
#define _DARWIN_C_SOURCE
#else
#define _POSIX_C_SOURCE 200809L
#endif
#define VK_NO_PROTOTYPES
#include <libretro.h>
#include <libretro_vulkan.h>
#include <string.h>
#include "hardware-timing.h"

_Static_assert(WIDTH > 36 && HEIGHT >= 2, "Need room for the moving bar");

static retro_environment_t environment;
static retro_video_refresh_t video;
static retro_input_poll_t poll;
static const struct retro_hw_render_interface_vulkan *api;
static VkPhysicalDeviceMemoryProperties memory;
static VkRenderPass pass;
static VkCommandPool pool;
static uint64_t frame;

struct slot {
    struct retro_vulkan_image output;
    VkDeviceMemory allocation;
    VkFramebuffer framebuffer;
    VkCommandBuffer cmd;
    VkEvent probe;
};
static struct slot slots[32];

#define DEVICE_FUNCTIONS(X) \
    X(CreateCommandPool) X(DestroyCommandPool) X(AllocateCommandBuffers) \
    X(CreateRenderPass) X(DestroyRenderPass) X(CreateFramebuffer) X(DestroyFramebuffer) \
    X(CreateImage) X(DestroyImage) X(CreateImageView) X(DestroyImageView) \
    X(GetImageMemoryRequirements) X(AllocateMemory) X(FreeMemory) X(BindImageMemory) \
    X(BeginCommandBuffer) X(EndCommandBuffer) X(CmdBeginRenderPass) X(CmdEndRenderPass) \
    X(CmdClearAttachments) X(CmdPipelineBarrier) X(QueueWaitIdle) \
    X(CreateEvent) X(DestroyEvent) X(CmdSetEvent) X(GetEventStatus)
#define DECLARE(name) static PFN_vk##name vk##name;
DEVICE_FUNCTIONS(DECLARE)

static void require(bool ok, const char *message)
{
    if (!ok) {
        fprintf(stderr, "vulkan-bench: %s\n", message);
        abort();
    }
}

#define CHECK(call) do { \
    VkResult result = (call); \
    if (result != VK_SUCCESS) { \
        fprintf(stderr, "vulkan-bench: %s returned %d\n", #call, (int)result); \
        abort(); \
    } \
} while (0)

static void context_reset(void)
{
    /* An unannounced reset means the previous context was lost. */
    memset(slots, 0, sizeof(slots));
    frame = 0;
    const struct retro_hw_render_interface *interface = NULL;
    require(environment(RETRO_ENVIRONMENT_GET_HW_RENDER_INTERFACE, &interface) && interface,
            "no hardware rendering interface");
    api = (const struct retro_hw_render_interface_vulkan *)interface;
    require(api->interface_type == RETRO_HW_RENDER_INTERFACE_VULKAN &&
            api->interface_version == RETRO_HW_RENDER_INTERFACE_VULKAN_VERSION &&
            api->instance && api->gpu && api->device && api->queue &&
            api->get_device_proc_addr && api->get_instance_proc_addr &&
            api->set_command_buffers && api->set_image && api->get_sync_index &&
            api->get_sync_index_mask && api->wait_sync_index && api->lock_queue &&
            api->unlock_queue, "missing Vulkan v5 interface");
    VkDevice device = api->device;
#define LOAD(name) \
    vk##name = (PFN_vk##name)api->get_device_proc_addr(device, "vk" #name); \
    require(vk##name != NULL, "missing vk" #name);
    DEVICE_FUNCTIONS(LOAD)
#undef LOAD
    PFN_vkGetPhysicalDeviceMemoryProperties properties = (PFN_vkGetPhysicalDeviceMemoryProperties)
        api->get_instance_proc_addr(api->instance, "vkGetPhysicalDeviceMemoryProperties");
    require(properties != NULL, "missing vkGetPhysicalDeviceMemoryProperties");
    properties(api->gpu, &memory);

    VkCommandPoolCreateInfo commands = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
        .queueFamilyIndex = api->queue_index
    };
    CHECK(vkCreateCommandPool(device, &commands, NULL, &pool));
    VkAttachmentDescription color = {
        .format = VK_FORMAT_R8G8B8A8_UNORM, .samples = VK_SAMPLE_COUNT_1_BIT,
        .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
        .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
        .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
        .finalLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL
    };
    VkAttachmentReference target = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription subpass = {
        .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
        .colorAttachmentCount = 1, .pColorAttachments = &target
    };
    /* Order the discard transition after any extra reads of a duplicated frame. */
    VkSubpassDependency reuse = {
        .srcSubpass = VK_SUBPASS_EXTERNAL, .dstSubpass = 0,
        .srcStageMask = VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
        .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
        .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT
    };
    VkRenderPassCreateInfo render = {
        .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &color,
        .subpassCount = 1, .pSubpasses = &subpass,
        .dependencyCount = 1, .pDependencies = &reuse
    };
    CHECK(vkCreateRenderPass(device, &render, NULL, &pass));
}

static void create_slot(struct slot *s)
{
    VkDevice device = api->device;
    VkImageCreateInfo image = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .flags = VK_IMAGE_CREATE_MUTABLE_FORMAT_BIT,
        .imageType = VK_IMAGE_TYPE_2D, .format = VK_FORMAT_R8G8B8A8_UNORM,
        .extent = {WIDTH, HEIGHT, 1}, .mipLevels = 1, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT |
                 VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED
    };
    VkImageViewCreateInfo *view = &s->output.create_info;
    *view = (VkImageViewCreateInfo){
        .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = image.format,
        .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}
    };
    CHECK(vkCreateImage(device, &image, NULL, &view->image));
    VkMemoryRequirements req;
    vkGetImageMemoryRequirements(device, view->image, &req);
    uint32_t type = 0;
    while (type < memory.memoryTypeCount && (!(req.memoryTypeBits & (1u << type)) ||
           !(memory.memoryTypes[type].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)))
        type++;
    require(type < memory.memoryTypeCount, "no device-local image memory");
    VkMemoryAllocateInfo alloc = {
        .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = type
    };
    CHECK(vkAllocateMemory(device, &alloc, NULL, &s->allocation));
    CHECK(vkBindImageMemory(device, view->image, s->allocation, 0));
    CHECK(vkCreateImageView(device, view, NULL, &s->output.image_view));
    s->output.image_layout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    VkFramebufferCreateInfo fb = {
        .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, .renderPass = pass,
        .attachmentCount = 1, .pAttachments = &s->output.image_view,
        .width = WIDTH, .height = HEIGHT, .layers = 1
    };
    CHECK(vkCreateFramebuffer(device, &fb, NULL, &s->framebuffer));
    VkCommandBufferAllocateInfo cmd = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool,
        .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1
    };
    CHECK(vkAllocateCommandBuffers(device, &cmd, &s->cmd));
    VkEventCreateInfo event = {.sType = VK_STRUCTURE_TYPE_EVENT_CREATE_INFO};
    CHECK(vkCreateEvent(device, &event, NULL, &s->probe));
}

/* Verify execution, not just callback counts, once per slot outside steady state. */
static void confirm(struct slot *s)
{
    if (!s->probe)
        return;
    require(vkGetEventStatus(api->device, s->probe) == VK_EVENT_SET,
            "frontend did not execute the Vulkan command buffer before slot reuse");
    fprintf(stderr, "vulkan-bench: %dx%d GPU command executed (sync index %td)\n",
            WIDTH, HEIGHT, s - slots);
    vkDestroyEvent(api->device, s->probe, NULL);
    s->probe = VK_NULL_HANDLE;
}

static void context_destroy(void)
{
    if (!api)
        return;
    api->lock_queue(api->handle);
    VkResult idle = vkQueueWaitIdle(api->queue);
    api->unlock_queue(api->handle);
    CHECK(idle);
    VkDevice device = api->device;
    vkDestroyCommandPool(device, pool, NULL);
    for (unsigned i = 0; i < 32; i++) {
        struct slot *s = &slots[i];
        if (!s->cmd)
            continue;
        confirm(s);
        vkDestroyFramebuffer(device, s->framebuffer, NULL);
        vkDestroyImageView(device, s->output.image_view, NULL);
        vkDestroyImage(device, s->output.create_info.image, NULL);
        vkFreeMemory(device, s->allocation, NULL);
    }
    vkDestroyRenderPass(device, pass, NULL);
    api = NULL;
}

static void record(struct slot *s)
{
    VkCommandBuffer cmd = s->cmd;
    VkCommandBufferBeginInfo begin = {
        .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT
    };
    CHECK(vkBeginCommandBuffer(cmd, &begin));
    VkClearValue blue = {.color.float32 = {0.1f, 0.2f, 0.4f, 1}};
    VkRenderPassBeginInfo render = {
        .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, .renderPass = pass,
        .framebuffer = s->framebuffer, .renderArea.extent = {WIDTH, HEIGHT},
        .clearValueCount = 1, .pClearValues = &blue
    };
    vkCmdBeginRenderPass(cmd, &render, VK_SUBPASS_CONTENTS_INLINE);
    VkClearAttachment amber = {
        .aspectMask = VK_IMAGE_ASPECT_COLOR_BIT, .clearValue.color.float32 = {1, 0.7f, 0, 1}
    };
    VkClearRect bar = {
        .rect.offset.x = (int32_t)((frame * 4) % (WIDTH - 32)),
        .rect.extent = {32, HEIGHT / 2}, .layerCount = 1
    };
    vkCmdClearAttachments(cmd, 1, &amber, 1, &bar);
    vkCmdEndRenderPass(cmd);

    /* Cover both sampling (RetroArch) and transfer reads (Retroflux). */
    VkImageMemoryBarrier ready = {
        .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
        .dstAccessMask = VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_TRANSFER_READ_BIT,
        .oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL, .newLayout = s->output.image_layout,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = s->output.create_info.image, .subresourceRange = s->output.create_info.subresourceRange
    };
    vkCmdPipelineBarrier(cmd, VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                         VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT | VK_PIPELINE_STAGE_TRANSFER_BIT,
                         0, 0, NULL, 0, NULL, 1, &ready);
    if (s->probe)
        vkCmdSetEvent(cmd, s->probe, VK_PIPELINE_STAGE_ALL_COMMANDS_BIT);
    CHECK(vkEndCommandBuffer(cmd));
}

void retro_run(void)
{
    require(api != NULL, "no Vulkan context");
    poll();
    uint32_t index = api->get_sync_index(api->handle);
    require(index < 32 && (api->get_sync_index_mask(api->handle) & (1u << index)),
            "invalid Vulkan sync index");
    /* Keep descriptors and images stable even across duplicates and mask changes.
     * Only this index's command buffer may be implicitly reset by Begin. */
    api->wait_sync_index(api->handle);
    struct slot *s = &slots[index];
    if (!s->cmd)
        create_slot(s);
    else
        confirm(s);
    record(s);
    api->set_image(api->handle, &s->output, 0, NULL, VK_QUEUE_FAMILY_IGNORED);
    api->set_command_buffers(api->handle, 1, &s->cmd);
    video(RETRO_HW_FRAME_BUFFER_VALID, WIDTH, HEIGHT, 0);
    measure_frame(++frame);
}

void retro_set_environment(retro_environment_t cb)
{
    environment = cb;
    bool contentless = true;
    environment(RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME, &contentless);
}

void retro_get_system_info(struct retro_system_info *info)
{
    *info = (struct retro_system_info){
        .library_name = "Vulkan benchmark", .library_version = "1", .valid_extensions = "pulse"
    };
}

void retro_get_system_av_info(struct retro_system_av_info *av)
{
    *av = (struct retro_system_av_info){
        .geometry = {WIDTH, HEIGHT, WIDTH, HEIGHT, (float)WIDTH / HEIGHT},
        .timing = {60, 48000}
    };
}

bool retro_load_game(const struct retro_game_info *game)
{
    struct retro_hw_render_callback hw = {
        .context_type = RETRO_HW_CONTEXT_VULKAN,
        .bottom_left_origin = false, .context_reset = context_reset, .context_destroy = context_destroy
    };
    frame = 0;
    /* Like hardware-bench.c, allow a library launch with a dummy save identity. */
    (void)game;
    return environment(RETRO_ENVIRONMENT_SET_HW_RENDER, &hw);
}

unsigned retro_api_version(void) { return RETRO_API_VERSION; }
void retro_init(void) {}
void retro_deinit(void) {}
void retro_reset(void) { frame = 0; }
void retro_unload_game(void) {}
void retro_set_video_refresh(retro_video_refresh_t cb) { video = cb; }
void retro_set_input_poll(retro_input_poll_t cb) { poll = cb; }
void retro_set_input_state(retro_input_state_t cb) { (void)cb; }
void retro_set_audio_sample(retro_audio_sample_t cb) { (void)cb; }
void retro_set_audio_sample_batch(retro_audio_sample_batch_t cb) { (void)cb; }
void retro_set_controller_port_device(unsigned port, unsigned device) { (void)port; (void)device; }
unsigned retro_get_region(void) { return RETRO_REGION_NTSC; }
void *retro_get_memory_data(unsigned id) { (void)id; return NULL; }
size_t retro_get_memory_size(unsigned id) { (void)id; return 0; }
size_t retro_serialize_size(void) { return 0; }
bool retro_serialize(void *data, size_t len) { (void)data; (void)len; return false; }
bool retro_unserialize(const void *data, size_t len) { (void)data; (void)len; return false; }
void retro_cheat_reset(void) {}
void retro_cheat_set(unsigned i, bool enabled, const char *code) { (void)i; (void)enabled; (void)code; }
bool retro_load_game_special(unsigned type, const struct retro_game_info *info, size_t count)
{
    (void)type; (void)info; (void)count;
    return false;
}
