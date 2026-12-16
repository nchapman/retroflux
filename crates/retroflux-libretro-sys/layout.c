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
