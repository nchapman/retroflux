// Emit compile-time Rust assertions using the native C compiler's layout.
#include <stdio.h>
#include "libretro.h"

#define CHECK_LAYOUT(KIND, T) \
    printf("const _: () = assert!(size_of::<" #T ">() == %zu);\n", sizeof(KIND T)); \
    printf("const _: () = assert!(align_of::<" #T ">() == %zu);\n", _Alignof(KIND T))
#define LAYOUT(T) CHECK_LAYOUT(struct, T)
#define ENUM(T) CHECK_LAYOUT(enum, T)
#define HW_CONTEXT(V) \
    printf("const _: () = assert!(" #V " == %d);\n", V)
#define NAMED_FIELD(T, F, RUST_F) \
    printf("const _: () = assert!(offset_of!(" #T ", " #RUST_F ") == %zu);\n", offsetof(struct T, F))
#define FIELD(T, F) NAMED_FIELD(T, F, F)

int main(void) {
    puts("#![allow(non_camel_case_types)]\ninclude!(\"bindings.rs\");\nuse std::mem::offset_of;");
    LAYOUT(retro_core_option_display);
    FIELD(retro_core_option_display, key);
    FIELD(retro_core_option_display, visible);
    LAYOUT(retro_core_options_update_display_callback);
    FIELD(retro_core_options_update_display_callback, callback);
    LAYOUT(retro_core_option_value);
    FIELD(retro_core_option_value, value);
    FIELD(retro_core_option_value, label);
    LAYOUT(retro_core_option_definition);
    FIELD(retro_core_option_definition, key);
    FIELD(retro_core_option_definition, desc);
    FIELD(retro_core_option_definition, info);
    FIELD(retro_core_option_definition, values);
    FIELD(retro_core_option_definition, default_value);
    LAYOUT(retro_core_options_intl);
    FIELD(retro_core_options_intl, us);
    FIELD(retro_core_options_intl, local);
    LAYOUT(retro_core_option_v2_category);
    FIELD(retro_core_option_v2_category, key);
    FIELD(retro_core_option_v2_category, desc);
    FIELD(retro_core_option_v2_category, info);
    LAYOUT(retro_core_option_v2_definition);
    FIELD(retro_core_option_v2_definition, key);
    FIELD(retro_core_option_v2_definition, desc);
    FIELD(retro_core_option_v2_definition, desc_categorized);
    FIELD(retro_core_option_v2_definition, info);
    FIELD(retro_core_option_v2_definition, info_categorized);
    FIELD(retro_core_option_v2_definition, category_key);
    FIELD(retro_core_option_v2_definition, values);
    FIELD(retro_core_option_v2_definition, default_value);
    LAYOUT(retro_core_options_v2);
    FIELD(retro_core_options_v2, categories);
    FIELD(retro_core_options_v2, definitions);
    LAYOUT(retro_core_options_v2_intl);
    FIELD(retro_core_options_v2_intl, us);
    FIELD(retro_core_options_v2_intl, local);
    LAYOUT(retro_variable);
    FIELD(retro_variable, key);
    FIELD(retro_variable, value);
    ENUM(retro_pixel_format);
    ENUM(retro_hw_context_type);
    HW_CONTEXT(RETRO_HW_CONTEXT_NONE);
    HW_CONTEXT(RETRO_HW_CONTEXT_OPENGL);
    HW_CONTEXT(RETRO_HW_CONTEXT_OPENGLES2);
    HW_CONTEXT(RETRO_HW_CONTEXT_OPENGL_CORE);
    HW_CONTEXT(RETRO_HW_CONTEXT_OPENGLES3);
    HW_CONTEXT(RETRO_HW_CONTEXT_OPENGLES_VERSION);
    HW_CONTEXT(RETRO_HW_CONTEXT_VULKAN);
    HW_CONTEXT(RETRO_HW_CONTEXT_D3D11);
    HW_CONTEXT(RETRO_HW_CONTEXT_D3D10);
    HW_CONTEXT(RETRO_HW_CONTEXT_D3D12);
    HW_CONTEXT(RETRO_HW_CONTEXT_D3D9);
    HW_CONTEXT(RETRO_HW_CONTEXT_RSX);
    HW_CONTEXT(RETRO_HW_CONTEXT_DEKO3D);
    HW_CONTEXT(RETRO_HW_CONTEXT_DUMMY);
    CHECK_LAYOUT(, retro_proc_address_t);
    CHECK_LAYOUT(, retro_hw_context_reset_t);
    CHECK_LAYOUT(, retro_hw_get_current_framebuffer_t);
    CHECK_LAYOUT(, retro_hw_get_proc_address_t);
    LAYOUT(retro_hw_render_callback);
    FIELD(retro_hw_render_callback, context_type);
    FIELD(retro_hw_render_callback, context_reset);
    FIELD(retro_hw_render_callback, get_current_framebuffer);
    FIELD(retro_hw_render_callback, get_proc_address);
    FIELD(retro_hw_render_callback, depth);
    FIELD(retro_hw_render_callback, stencil);
    FIELD(retro_hw_render_callback, bottom_left_origin);
    FIELD(retro_hw_render_callback, version_major);
    FIELD(retro_hw_render_callback, version_minor);
    FIELD(retro_hw_render_callback, cache_context);
    FIELD(retro_hw_render_callback, context_destroy);
    FIELD(retro_hw_render_callback, debug_context);
    ENUM(retro_language);
    ENUM(retro_av_enable_flags);
    ENUM(retro_log_level);
    ENUM(retro_message_target);
    ENUM(retro_message_type);
    LAYOUT(retro_message);
    FIELD(retro_message, msg);
    FIELD(retro_message, frames);
    LAYOUT(retro_message_ext);
    FIELD(retro_message_ext, msg);
    FIELD(retro_message_ext, duration);
    FIELD(retro_message_ext, priority);
    FIELD(retro_message_ext, level);
    FIELD(retro_message_ext, target);
    NAMED_FIELD(retro_message_ext, type, type_);
    FIELD(retro_message_ext, progress);
    LAYOUT(retro_log_callback);
    FIELD(retro_log_callback, log);
    LAYOUT(retro_frame_time_callback);
    FIELD(retro_frame_time_callback, callback);
    FIELD(retro_frame_time_callback, reference);
    LAYOUT(retro_audio_buffer_status_callback);
    FIELD(retro_audio_buffer_status_callback, callback);
    ENUM(retro_rumble_effect);
    printf("const _: () = assert!(RETRO_RUMBLE_STRONG == %d);\n", RETRO_RUMBLE_STRONG);
    printf("const _: () = assert!(RETRO_RUMBLE_WEAK == %d);\n", RETRO_RUMBLE_WEAK);
    LAYOUT(retro_rumble_interface);
    FIELD(retro_rumble_interface, set_rumble_state);
    LAYOUT(retro_input_descriptor);
    FIELD(retro_input_descriptor, port);
    FIELD(retro_input_descriptor, device);
    FIELD(retro_input_descriptor, index);
    FIELD(retro_input_descriptor, id);
    FIELD(retro_input_descriptor, description);
    LAYOUT(retro_controller_description);
    FIELD(retro_controller_description, desc);
    FIELD(retro_controller_description, id);
    LAYOUT(retro_controller_info);
    FIELD(retro_controller_info, types);
    FIELD(retro_controller_info, num_types);
    LAYOUT(retro_system_content_info_override);
    FIELD(retro_system_content_info_override, extensions);
    FIELD(retro_system_content_info_override, need_fullpath);
    FIELD(retro_system_content_info_override, persistent_data);
    LAYOUT(retro_game_info_ext);
    FIELD(retro_game_info_ext, full_path);
    FIELD(retro_game_info_ext, archive_path);
    FIELD(retro_game_info_ext, archive_file);
    FIELD(retro_game_info_ext, dir);
    FIELD(retro_game_info_ext, name);
    FIELD(retro_game_info_ext, ext);
    FIELD(retro_game_info_ext, meta);
    FIELD(retro_game_info_ext, data);
    FIELD(retro_game_info_ext, size);
    FIELD(retro_game_info_ext, file_in_archive);
    FIELD(retro_game_info_ext, persistent_data);
    LAYOUT(retro_system_info);
    FIELD(retro_system_info, library_name);
    FIELD(retro_system_info, library_version);
    FIELD(retro_system_info, valid_extensions);
    FIELD(retro_system_info, need_fullpath);
    FIELD(retro_system_info, block_extract);
    LAYOUT(retro_game_info);
    FIELD(retro_game_info, path);
    FIELD(retro_game_info, data);
    FIELD(retro_game_info, size);
    FIELD(retro_game_info, meta);
    LAYOUT(retro_system_av_info);
    FIELD(retro_system_av_info, geometry);
    FIELD(retro_system_av_info, timing);
    LAYOUT(retro_game_geometry);
    FIELD(retro_game_geometry, base_width);
    FIELD(retro_game_geometry, base_height);
    FIELD(retro_game_geometry, max_width);
    FIELD(retro_game_geometry, max_height);
    FIELD(retro_game_geometry, aspect_ratio);
    LAYOUT(retro_system_timing);
    FIELD(retro_system_timing, fps);
    FIELD(retro_system_timing, sample_rate);
    return 0;
}
