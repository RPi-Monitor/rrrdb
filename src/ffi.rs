//! Interface C (ABI publique) du crate — prototype P03.
//!
//! Règles de la frontière FFI (INTEGRATION_PERL.md §2) : types simples uniquement,
//! aucun objet Rust (`String`, `Vec`, …) ne traverse la frontière, aucun `panic`
//! ne s'échappe (les fonctions FFI doivent rester `catch_unwind`-sûres à terme).

/// Version de l'ABI C exposée par le crate.
pub const ABI_VERSION: u32 = 1;

/// Retourne la version de l'ABI C exposée par le crate.
///
/// Fonction triviale de prototype (P03) : prouve que la chaîne
/// Rust → C → Perl fonctionne avant d'écrire le moteur RRD.
#[no_mangle]
pub extern "C" fn rrrdb_abi_version() -> u32 {
    ABI_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_version_is_exposed() {
        assert_eq!(rrrdb_abi_version(), ABI_VERSION);
    }
}
