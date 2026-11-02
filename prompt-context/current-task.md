# Tâche courante

- **Étape active :** P43 — Implémenter la sémantique `UNKNOWN` (`PLAN.md`)
- **État :** P42 terminée et clôturée ; P43 en attente de `DÉMARRE P43`
- **Dernière étape validée :** P42 — Primary Data Points (PDP) : `compute_pdp(ds, pdp, value, resolved)` dans `src/pdp.rs` retourne `PdpResult { value, unknown_sec, last_ds }` ; GAUGE = valeur telle quelle, DERIVE = `(v − last_v) / elapsed` (NaN si `last_ds == "U"`), heartbeat `elapsed > heartbeat → U`, min/max hors bornes → U, `U` en entrée → U, `unknown_sec` accumulé tant que U et remis à 0 sinon, `last_ds` toujours mis à jour ; 28 tests unitaires + 8 tests d'intégration `tests/integration/p42_pdp.rs` (dont 5 différentiels avec l'oracle `rrdtool`, normalisation locale du séparateur décimal) ; 170 tests unitaires + 56 intégration OK sur x86_64, docker amd64/arm64/armhf ; clippy/fmt OK ; couverture combinée 100 % lignes/branches (production, ADR-013) ; mutation 246 tués / 4 équivalents (ADR-012 ×3 + ADR-016 ×1) / 37 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P43`
- **Prochaine action :** présenter le périmètre de P43 (sémantique `UNKNOWN` : propagation de `U`, heartbeat, premières mises à jour, intervalles sans données, table de décision exhaustive) avant tout travail.
