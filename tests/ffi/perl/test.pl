#!/usr/bin/env perl
# test.pl — prototype P03 : appelle le crate Rust depuis Perl via le pont XS.
use strict;
use warnings;
use lib 'blib/lib', 'blib/arch';
use RPiMonitor::RRD::Rust;

my $v = RPiMonitor::RRD::Rust::abi_version();
print "abi_version from Perl = $v\n";
exit($v == 1 ? 0 : 1);
