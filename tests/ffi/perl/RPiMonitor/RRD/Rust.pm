package RPiMonitor::RRD::Rust;
# Module Perl minimal de prototype (P03) : pont XS vers le crate Rust.
use strict;
use warnings;
use XSLoader;

our $VERSION = '0.01';

XSLoader::load('RPiMonitor::RRD::Rust', $VERSION);

1;
