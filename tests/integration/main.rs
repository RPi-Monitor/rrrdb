//! Entry point of the rrrdb crate integration tests.

mod common;
mod issue51_mutation_triage;
mod issue52_extract_mutation_log;
mod p02_format_skeleton;
mod p123_coverage_gate;
mod p31_write_minimal;
mod p32_create_minimal;
mod p33_create_profiles;
mod p34_create_security;
mod p40_read_validate;
mod p41_time_validation;
mod p42_pdp;
mod p43_unknown;
mod p44_rra_update;
mod p45_update_e2e;
mod p46_update_integrity;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
mod p50_differential;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
mod p51_javascriptrrd;
mod p70_properties;
mod p71_fuzz;
mod p72_portability;
