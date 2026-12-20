# Target architectures

Supported architectures are little-endian armhf, arm64, x86_64 and i686. The RRD format uses the native C layout, including the width of `unsigned long` and `time_t`, so the format code handles each target width explicitly and compatibility tests cover every architecture; big-endian targets are rejected at compile time.
