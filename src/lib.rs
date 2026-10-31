//! rrrdb — crate Rust natif compatible avec le format RRDtool, pour RPi-Monitor.
//!
//! Périmètre V1 (ADR-001..007) : écriture du format RRD standard version `0003`,
//! types DS `GAUGE` et `DERIVE`, architectures little-endian (x86_64, arm64, armhf).
//!
//! P02 : squelette minimal d'un fichier RRD — header + 1 DS + 1 RRA, sans logique
//! de mise à jour.

pub mod ffi;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

/// Magic float du format RRD. Les lecteurs (rrdtool, javascriptrrd) s'en servent
/// pour détecter la taille des entiers natifs et l'endianness du fichier.
pub const FLOAT_COOKIE: f64 = 8.642135e+130;

/// Version du format RRD écrite par ce crate (ADR-002) : 4 caractères + NUL.
pub const RRD_VERSION: [u8; 5] = *b"0003\0";

/// Magic du fichier RRD (4 octets : `RRD` + NUL).
pub const RRD_MAGIC: [u8; 4] = *b"RRD\0";

/// Largeur en octets d'un `unsigned long` C natif sur la cible de compilation.
/// Le format RRD reprend le layout C natif (ADR-007) : 8 octets sur x86_64/arm64,
/// 4 octets sur armhf.
#[cfg(target_pointer_width = "64")]
pub const ULONG_SIZE: usize = 8;
/// Largeur en octets d'un `unsigned long` C natif sur la cible de compilation (32 bits).
#[cfg(target_pointer_width = "32")]
pub const ULONG_SIZE: usize = 4;

/// Alignement d'un `unsigned long` C natif sur la cible.
#[cfg(target_pointer_width = "64")]
const ULONG_ALIGN: usize = 8;
/// Alignement d'un `unsigned long` C natif sur la cible (32 bits).
#[cfg(target_pointer_width = "32")]
const ULONG_ALIGN: usize = 4;

/// `time_t` C a la même taille/alignement que `long` sur Linux.
const TIME_T_SIZE: usize = ULONG_SIZE;
const TIME_T_ALIGN: usize = ULONG_ALIGN;

/// Alignement d'un `double` C natif sur la cible (8 sur x86_64, arm64 et armhf EABI).
const DOUBLE_ALIGN: usize = std::mem::align_of::<f64>();

/// Nombre de doubles `par[10]` dans chaque structure d'en-tête.
const PAR_COUNT: usize = 10;

/// Longueur fixe d'un nom de DS (`ds_nam[20]`).
const DS_NAM_LEN: usize = 20;
/// Longueur fixe d'un type de DS (`dst[20]`).
const DST_LEN: usize = 20;
/// Longueur fixe d'un nom de CF (`cf_nam[20]`).
const CF_NAM_LEN: usize = 20;
/// Longueur fixe de `last_ds[30]` dans `pdp_prep`.
const LAST_DS_LEN: usize = 30;

/// Writer qui suit la position courante et insère le padding d'alignement C
/// (le format RRD reprend le layout mémoire natif, ADR-007).
struct AlignedWriter<W: Write> {
    inner: W,
    pos: usize,
}

impl<W: Write> AlignedWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, pos: 0 }
    }

    /// Écrit des octets et avance la position.
    fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.inner.write_all(bytes)?;
        self.pos += bytes.len();
        Ok(())
    }

    /// Insère du padding (zéros) jusqu'à l'alignement demandé, comme le ferait
    /// le compilateur C pour le champ suivant d'une structure `repr(C)`.
    fn pad_to(&mut self, align: usize) -> io::Result<()> {
        let rem = self.pos % align;
        if rem != 0 {
            let pad = align - rem;
            self.write_bytes(&vec![0u8; pad])?;
        }
        Ok(())
    }

    /// Écrit un `unsigned long` natif (little-endian, taille/align natifs).
    fn write_ulong(&mut self, v: u64) -> io::Result<()> {
        self.pad_to(ULONG_ALIGN)?;
        let bytes: &[u8] = match ULONG_SIZE {
            8 => &v.to_le_bytes(),
            4 => &(v as u32).to_le_bytes(),
            _ => unreachable!("ULONG_SIZE vaut 4 ou 8"),
        };
        self.write_bytes(bytes)
    }

    /// Écrit un `double` natif (little-endian, alignement natif).
    fn write_double(&mut self, v: f64) -> io::Result<()> {
        self.pad_to(DOUBLE_ALIGN)?;
        self.write_bytes(&v.to_le_bytes())
    }

    /// Écrit un champ chaîne de longueur fixe, complété par des NUL.
    fn write_fixed_str(&mut self, s: &str, len: usize) -> io::Result<()> {
        let bytes = s.as_bytes();
        if bytes.len() > len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("chaîne trop longue ({} > {})", bytes.len(), len),
            ));
        }
        self.write_bytes(bytes)?;
        let pad = len - bytes.len();
        if pad > 0 {
            self.write_bytes(&vec![0u8; pad])?;
        }
        Ok(())
    }

    /// Écrit `par[10]` : `par[0]` = `first`, le reste à zéro.
    fn write_par(&mut self, first: f64) -> io::Result<()> {
        self.write_double(first)?;
        for _ in 1..PAR_COUNT {
            self.write_double(0.0)?;
        }
        Ok(())
    }
}

/// Paramètres du squelette P02 : 1 DS `GAUGE`, 1 RRA `AVERAGE`.
pub struct SkeletonSpec {
    /// Pas de base en secondes (`pdp_step`).
    pub step: u64,
    /// Horodatage de départ (`last_up`).
    pub start: i64,
    /// Nom de la source de données.
    pub ds_name: &'static str,
    /// Type de la source de données (`GAUGE` ou `DERIVE` en V1).
    pub ds_type: &'static str,
    /// Heartbeat de la DS en secondes.
    pub heartbeat: f64,
    /// Fonction de consolidation de la RRA (`AVERAGE` en V1).
    pub rra_cf: &'static str,
    /// Facteur `xff` de la RRA.
    pub xff: f64,
    /// Nombre de PDP par point consolidé.
    pub pdp_cnt: u64,
    /// Nombre de lignes de la RRA.
    pub row_cnt: u64,
}

impl Default for SkeletonSpec {
    fn default() -> Self {
        Self {
            step: 10,
            start: 0,
            ds_name: "value",
            ds_type: "GAUGE",
            heartbeat: 600.0,
            rra_cf: "AVERAGE",
            xff: 0.5,
            pdp_cnt: 1,
            row_cnt: 10,
        }
    }
}

/// Écrit un squelette minimal de fichier RRD version `0003` : header, 1 DS, 1 RRA,
/// structures `prep` et pointeur, puis les données initialisées à NaN (unknown).
///
/// Aucun calcul de mise à jour n'est effectué (P02).
pub fn write_skeleton(path: &Path, spec: &SkeletonSpec) -> io::Result<()> {
    let file = File::create(path)?;
    let mut w = AlignedWriter::new(BufWriter::new(file));

    // --- stat_head ---
    w.write_bytes(&RRD_MAGIC)?;
    w.write_bytes(&RRD_VERSION)?;
    w.write_double(FLOAT_COOKIE)?; // padding implicite avant le double
    w.write_ulong(1)?; // ds_cnt
    w.write_ulong(1)?; // rra_cnt
    w.write_ulong(spec.step)?; // pdp_step
    w.write_par(0.0)?; // par[10] du header (inutilisé en 0003)

    // --- ds_def[1] ---
    w.write_fixed_str(spec.ds_name, DS_NAM_LEN)?;
    w.write_fixed_str(spec.ds_type, DST_LEN)?;
    // par[0] = heartbeat, par[1] = min (NaN = U), par[2] = max (NaN = U)
    w.write_double(spec.heartbeat)?;
    w.write_double(f64::NAN)?;
    w.write_double(f64::NAN)?;
    for _ in 3..PAR_COUNT {
        w.write_double(0.0)?;
    }

    // --- rra_def[1] ---
    w.write_fixed_str(spec.rra_cf, CF_NAM_LEN)?;
    w.write_ulong(spec.row_cnt)?;
    w.write_ulong(spec.pdp_cnt)?;
    w.write_par(spec.xff)?; // par[0] = xff

    // --- live_head (version 0003 : last_up + last_up_usec) ---
    w.pad_to(TIME_T_ALIGN)?;
    w.write_bytes(&(spec.start as u64).to_le_bytes()[..TIME_T_SIZE])?; // last_up (time_t)
    w.write_ulong(0)?; // last_up_usec

    // --- pdp_prep[1] ---
    w.write_fixed_str("", LAST_DS_LEN)?; // last_ds vide
    w.write_par(0.0)?; // scratch[10]

    // --- cdp_prep[1] ---
    w.write_par(0.0)?; // scratch[10]

    // --- rra_ptr[1] ---
    w.write_ulong(0)?; // cur_row

    // --- data : row_cnt * ds_cnt doubles, initialisés à NaN (unknown) ---
    for _ in 0..spec.row_cnt {
        w.write_double(f64::NAN)?;
    }

    w.inner.flush()
}

/// Taille totale attendue du fichier squelette pour la cible de compilation,
/// padding d'alignement C inclus.
pub fn skeleton_len(row_cnt: u64) -> usize {
    fn align_up(v: usize, align: usize) -> usize {
        v.div_ceil(align) * align
    }
    let mut pos = 0;
    // stat_head
    pos += 4 + 5;
    pos = align_up(pos, DOUBLE_ALIGN) + 8; // float_cookie
    pos += 3 * ULONG_SIZE; // ds_cnt, rra_cnt, pdp_step
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8; // par[10]
                                                       // ds_def
    pos += DS_NAM_LEN + DST_LEN;
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // rra_def
    pos += CF_NAM_LEN;
    pos = align_up(pos, ULONG_ALIGN) + 2 * ULONG_SIZE; // row_cnt, pdp_cnt
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // live_head
    pos = align_up(pos, TIME_T_ALIGN) + 2 * TIME_T_SIZE;
    // pdp_prep
    pos += LAST_DS_LEN;
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // cdp_prep
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // rra_ptr
    pos = align_up(pos, ULONG_ALIGN) + ULONG_SIZE;
    // data
    pos = align_up(pos, DOUBLE_ALIGN) + row_cnt as usize * 8;
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_file_has_valid_magic_and_version() {
        let dir = std::env::temp_dir();
        let path = dir.join("rrrdb_p02_test_magic.rrd");
        let spec = SkeletonSpec::default();
        write_skeleton(&path, &spec).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        assert_eq!(&bytes[4..9], b"0003\0");
        // float_cookie aligné sur DOUBLE_ALIGN après magic+version
        let cookie_off = 9usize.div_ceil(DOUBLE_ALIGN) * DOUBLE_ALIGN;
        let cookie = f64::from_le_bytes(bytes[cookie_off..cookie_off + 8].try_into().unwrap());
        assert_eq!(cookie, FLOAT_COOKIE);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn skeleton_file_has_expected_size() {
        let dir = std::env::temp_dir();
        let path = dir.join("rrrdb_p02_test_size.rrd");
        let spec = SkeletonSpec::default();
        write_skeleton(&path, &spec).unwrap();

        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len() as usize, skeleton_len(spec.row_cnt));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn fixed_str_rejects_too_long_input() {
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        let result = w.write_fixed_str(&"x".repeat(21), 20);
        assert!(result.is_err());
    }
}
