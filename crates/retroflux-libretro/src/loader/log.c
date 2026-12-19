#include "libretro.h"
#include <stdarg.h>
#include <stdio.h>

enum { MAX_TEXT = 4095 };

void retroflux_message(enum retro_log_level level, const char *text)
{
    const char *label;
    switch (level) {
    case RETRO_LOG_DEBUG: label = "DEBUG"; break;
    case RETRO_LOG_INFO:  label = "INFO"; break;
    case RETRO_LOG_WARN:  label = "WARN"; break;
    case RETRO_LOG_ERROR: label = "ERROR"; break;
    default:              label = "UNKNOWN"; break;
    }

    int len = 0;
    while (len < MAX_TEXT && text[len])
        ++len;
    while (len && (text[len - 1] == '\n' || text[len - 1] == '\r'))
        --len;
    if (len)
        fprintf(stderr, "[core %s] %.*s\n", label, len, text);
}

/* Stable Rust can call but cannot define a variadic C callback. */
static void log_message(enum retro_log_level level, const char *fmt, va_list args)
{
    char text[MAX_TEXT + 1];
    if (fmt && vsnprintf(text, sizeof text, fmt, args) >= 0)
        retroflux_message(level, text);
}

void RETRO_CALLCONV retroflux_log(enum retro_log_level level, const char *fmt, ...)
{
    /* Some arcade cores log each CPU timeslice. Skip even formatting it. */
    if (level == RETRO_LOG_DEBUG)
        return;
    va_list args;
    va_start(args, fmt);
    log_message(level, fmt, args);
    va_end(args);
}

void RETRO_CALLCONV retroflux_log_warn(enum retro_log_level level, const char *fmt, ...)
{
    if (level == RETRO_LOG_DEBUG || level == RETRO_LOG_INFO)
        return;
    va_list args;
    va_start(args, fmt);
    log_message(level, fmt, args);
    va_end(args);
}

void RETRO_CALLCONV retroflux_log_verbose(enum retro_log_level level, const char *fmt, ...)
{
    va_list args;
    va_start(args, fmt);
    log_message(level, fmt, args);
    va_end(args);
}
