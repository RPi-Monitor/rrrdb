# P124 — Balayage d'hygiène : commentaires périmés, micro-nettoyages, représentations

**État initial :** à préparer.

## Objectif

La revue 20291127 listait des commentaires faux ou périmés (corrigés en partie depuis), un `checked_add` incohérent dans `compute_layout` (`src/format.rs` : `pos.checked_add(cdp_bytes)` part de `pos` et non de `cdp_prep_off` — sans effet observable aujourd'hui, la différence étant absorbée par l'alignement suivant), et des représentations parallèles (`DsDef`/`DsDefInfo`, `PdpPrep`/`PdpPrepState`, `CdpPrep`/`CdpPrepState`).

## Plan de travail

Balayer les commentaires de `src/` à la recherche de revendications périmées, chacune vérifiée contre le code ; corriger `compute_layout` pour partir de `cdp_prep_off` (aucun changement de comportement, à prouver par les tests et la campagne de mutants ciblée) ; décider pour les doubles représentations : split intentionnel documenté (ADR) ou déduplication. Aucun changement de comportement ni de format de fichier.

## Acceptation

Aucun commentaire périmé restant dans `src/` ; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, couverture combinée 100 % et mutants ciblés sur les fichiers `src/` modifiés passent ; la décision sur les représentations est consignée. La décision (corriger, reporter ou classer sans action) est validée par l'utilisateur avant de retirer l'étape de `roadmap.md`.
