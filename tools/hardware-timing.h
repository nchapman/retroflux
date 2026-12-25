/* Same observation points in both contentless cores, independent of frontend.
 * Process CPU includes driver and display threads, but not GPU execution. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#ifdef __APPLE__
#include <sys/resource.h>
#endif

enum { WARMUP = 30, INTERVAL = 180 };
static double wall_start, cpu_start, previous, intervals[INTERVAL];

static int compare_interval(const void *a, const void *b)
{
    double x = *(const double *)a, y = *(const double *)b;
    return (x > y) - (x < y);
}

static double seconds(clockid_t clock)
{
    struct timespec t;
    if (clock_gettime(clock, &t))
        abort();
    return (double)t.tv_sec + t.tv_nsec * 1e-9;
}

static void measure_frame(uint64_t frame)
{
    if (frame < WARMUP || frame > WARMUP + INTERVAL)
        return;
    double now = seconds(CLOCK_MONOTONIC);
    if (frame == WARMUP) {
        wall_start = previous = now;
        cpu_start = seconds(CLOCK_PROCESS_CPUTIME_ID);
        return;
    }
    uint64_t n = frame - WARMUP;
    intervals[n - 1] = (now - previous) * 1000;
    previous = now;
    if (n == INTERVAL) {
        double elapsed = now - wall_start;
        double cpu = seconds(CLOCK_PROCESS_CPUTIME_ID) - cpu_start;
        qsort(intervals, INTERVAL, sizeof(double), compare_interval);
        fprintf(stderr, "hardware-bench: %dx%d %llu frames after %d warmup: "
                "%.2f fps, %.3f ms process CPU/frame, %.3f ms p95 interval\n", WIDTH, HEIGHT,
                (unsigned long long)n, WARMUP, n / elapsed, cpu * 1000 / n,
                intervals[INTERVAL * 95 / 100 - 1]);
#ifdef __APPLE__
        struct rusage usage;
        if (getrusage(RUSAGE_SELF, &usage))
            abort();
        fprintf(stderr, "hardware-bench: %ld bytes peak process RSS through frame %llu\n",
                usage.ru_maxrss, (unsigned long long)frame);
#endif
    }
}
