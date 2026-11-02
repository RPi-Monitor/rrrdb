# Tâche courante

- **Étape active :** P44 — Implémenter l'actualisation des RRA (`PLAN.md`)
- **État :** P43 terminée et clôturée ; P44 en attente de `DÉMARRE P44`
- **Dernière étape validée :** P43 — Sémantique `UNKNOWN` : nouveau module `src/unknown.rs` avec `is_unknown(f64)`, `UnknownReason` (5 variantes : `SubmittedUnknown`, `HeartbeatExceeded`, `OutOfBounds`, `NoPreviousValue`, `UnparseableLastDs`) et `classify_pdp(ds, pdp, value, resolved) -> Option<UnknownReason>` (table de décision miroir de `compute_pdp`) ; 30 tests unitaires + 12 tests d'intégration `tests/integration/p43_unknown.rs` (dont 3 différentiels oracle `rrdtool`) ; 200 tests unitaires + 68 intégration OK ; clippy/fmt OK ; `unknown.rs` 100 % lignes/branches (combiné x86_64+i686, ADR-013) ; mutation 307 mutants : 265 tués / 4 équivalents (ADR-012 ×3 + ADR-016 ×1) / 38 non viables. Fix transverse committé à part : nettoyage fiable des répertoires de test (guard RAII `TempDir` sur `target/tmp` au lieu de `/tmp` tmpfs 16 GiB).
- **En attente de l'utilisateur :** `DÉMARRE P44`
- **Prochaine action :** présenter le périmètre de P44 (actualisation des RRA : consolidation, `xff`, nombre de PDPs requis, pointeurs circulaires, retour au début du ring, périodes manquantes) avant tout travail.
