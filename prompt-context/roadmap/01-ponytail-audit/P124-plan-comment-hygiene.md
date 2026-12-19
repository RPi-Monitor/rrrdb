# P124 — Balayage d'hygiène : commentaires périmés, micro-nettoyages, représentations

**État initial :** à préparer.

## Objectif

La revue 20291127 listait des commentaires faux ou périmés (corrigés en partie depuis), un `checked_add` incohérent dans `compute_layout` (`src/format.rs` : `pos.checked_add(cdp_bytes)` part de `pos` et non de `cdp_prep_off` — sans effet observable aujourd'hui, la différence étant absorbée par l'alignement suivant ; **correction déléguée à P125**), et des représentations parallèles (`DsDef`/`DsDefInfo`, `PdpPrep`/`PdpPrepState`, `CdpPrep`/`CdpPrepState`).

## Plan de travail

Balayer les commentaires de `src/` à la recherche de revendications périmées, chacune vérifiée contre le code ; **la correction de `compute_layout` est déléguée à P125** ; décider pour les doubles représentations : split intentionnel documenté (ADR) ou déduplication — **option A retenue (split intentionnel documenté), texte ADR-043 soumis à validation explicite**. Aucun changement de comportement ni de format de fichier.

## Acceptation

Aucun commentaire périmé restant dans `src/` ; `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, couverture combinée 100 % et mutants ciblés sur les fichiers `src/` modifiés passent ; la décision sur les représentations est consignée. La décision (corriger, reporter ou classer sans action) est validée par l'utilisateur avant de retirer l'étape de `roadmap.md`.
