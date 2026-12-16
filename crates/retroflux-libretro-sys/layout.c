// Emit compile-time Rust assertions using the native C compiler's layout.
#include <stdio.h>
#include "libretro.h"

#define LAYOUT(T) \
    printf("const _: () = assert!(size_of::<" #T ">() == %zu);\n", sizeof(struct T)); \
    printf("const _: () = assert!(align_of::<" #T ">() == %zu);\n", _Alignof(struct T))
#define FIELD(T, F) \
    printf("const _: () = assert!(offset_of!(" #T ", " #F ") == %zu);\n", offsetof(struct T, F))

int main(void) {
    puts("#![allow(non_camel_case_types)]\ninclude!(\"bindings.rs\");\nuse std::mem::offset_of;");
    LAYOUT(retro_core_option_display);
    FIELD(retro_core_option_display, key);
    FIELD(retro_core_option_display, visible);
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
    printf("const _: () = assert!(size_of::<retro_pixel_format>() == %zu);\n", sizeof(enum retro_pixel_format));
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
