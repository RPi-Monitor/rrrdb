# P125 — Correction de l’incohérence de `compute_layout` (bloc `cdp_prep`)

**État initial :** à préparer.

## Contexte

Relevé en P124 (balayage d’hygiène) : dans `compute_layout` (`src/format.rs`), le
calcul de fin du bloc `cdp_prep` partait de `pos` (non aligné) au lieu de
`cdp_prep_off` (aligné) : `pos = pos.checked_add(cdp_bytes)?`.

Analyse de l’impact :

- `CdpPrep::ALIGN = DOUBLE_ALIGN` et `RraPtr::ALIGN = ULONG_ALIGN` sont égaux sur
  les deux largeurs (8 sur x86_64, 4 sur i686), et `CdpPrep::ENCODED_LEN = 80`
  est multiple de cet alignement : les deux formes donnent le même `rra_ptr_off`,
  donc les mêmes `data_off` et `total_len`. **Aucun effet observable actuel** sur
  le layout ou le format de fichier.
- Seule différence théorique : à la frontière d’overflow `u64`, la forme corrigée
  additionne le padding d’alignement en plus et détecte l’overflow légèrement
  plus tôt (plus sûr) ; ces specs sont de toute façon rejetées par
  `MAX_FILE_SIZE` (ADR-015).

Cette incohérence de forme était noyée dans un balayage de commentaires ; elle
mérite une étape dédiée avec sa validation propre, **avant** la campagne complète
de mutation P122 (ADR-034).

## Objectif

Corriger `compute_layout` pour partir de `cdp_prep_off`, avec sa validation
dédiée (tests, couverture combinée, mutants ciblés sur `src/format.rs`), sans
changement de comportement ni de format de fichier.

## Plan de travail

- Appliquer la correction : `pos = cdp_prep_off.checked_add(cdp_bytes)?`, avec un
  commentaire expliquant pourquoi les deux formes coïncident (constantes
  d’alignement et `ENCODED_LEN` multiple de l’alignement).
- Adapter si nécessaire les tests unitaires de `compute_layout` pour verrouiller
  les offsets sur les deux largeurs.
- **Note d’état (2026-12-19) :** la correction avait initialement été appliquée
  dans l’arbre de travail de P124 (non commité). À la décision de l’utilisateur,
  le hunk est **retiré de P124** : P125 en est l’unique propriétaire et le
  correctif est à (ré)appliquer dans cette étape.

## Acceptation

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`,
couverture combinée x86_64 + i686 à 100 % lignes/branches de production et
mutants ciblés sur `src/format.rs` passent, zéro nouveau survivant non trié.
La campagne complète et le re-référencement groupé des coordonnées restent
lancés en P122.
