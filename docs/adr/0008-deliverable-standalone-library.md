# Deliverable: standalone Rust library

`rrrdb` is a pure Rust library with a fully typed public API: no FFI, no C headers, no Perl module, no CLI, and no `rrdtool` call at runtime. The Rust port of RPi-Monitor is a separate project that will link `rrrdb` statically; a Perl bridge, if used, is only an external verification harness, not a deliverable of this crate.
