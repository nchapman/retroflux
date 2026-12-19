# Ubuntu 24.04 amd64. Only the runtime is cached; stream the approved inputs
# into an unprivileged, offline container for each smoke run.
FROM ubuntu:24.04@sha256:b70dd3c4c01054b2d52f59986b17a9b070612a0a8eee1bc8a8dde885bd120e18
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    python3 xvfb xauth pulseaudio mesa-vulkan-drivers libgl1-mesa-dri libegl1 libegl-mesa0 \
    libgl1 libglx-mesa0 libvulkan1 libxkbcommon-x11-0 libpulse0 libxinerama1 libxv1 \
    libxrandr2 libxxf86vm1 libxi6 libx11-xcb1 libwayland-egl1 libxss1 libxcursor1 \
    libsdl2-2.0-0 libjack-jackd2-0 libv4l-0 && rm -rf /var/lib/apt/lists/* \
    && useradd --create-home tester
USER tester
WORKDIR /home/tester
ENV XDG_RUNTIME_DIR=/home/tester/runtime GALLIUM_DRIVER=llvmpipe LP_NATIVE_VECTOR_WIDTH=128
CMD set -eu; mkdir -m 700 "$XDG_RUNTIME_DIR"; tar xf -; \
    RetroArch-Linux-x86_64/RetroArch-Linux-x86_64.AppImage --appimage-extract >/dev/null; \
    pulseaudio --start; \
    exec xvfb-run -a python3 -B tools/desktop_smoke.py target/candidates/linux-x86_64 \
        target/probes squashfs-root/AppRun --control target/control_libretro.so
