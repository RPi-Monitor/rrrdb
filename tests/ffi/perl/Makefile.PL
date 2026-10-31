use strict;
use warnings;
use Config;
use Cwd qw(abs_path);
use ExtUtils::MakeMaker;

# Chemin complet vers l'archive statique Rust (copiée en .bin par run.sh pour
# contourner le nettoyage des .a sur cette machine), surchargeable par RRRDB_A.
my $a = $ENV{RRRDB_A} || abs_path('../lib/librrrdb.bin');

WriteMakefile(
    NAME         => 'RPiMonitor::RRD::Rust',
    VERSION_FROM => 'RPiMonitor/RRD/Rust.pm',
    PM           => { 'RPiMonitor/RRD/Rust.pm' => '$(INST_LIB)/RPiMonitor/RRD/Rust.pm' },
    XS           => { 'Rust.xs' => 'Rust.c' },
    # La staticlib Rust est linkée directement dans l'extension Perl.
    OBJECT       => "Rust.o $a",
);
