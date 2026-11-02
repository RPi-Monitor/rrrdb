# Tâche courante

- **Étape active :** P42 — Implémenter les Primary Data Points (PDP) (`PLAN.md`)
- **État :** P41 terminée et clôturée (`bf760fe`) ; P42 en attente de `DÉMARRE P42`
- **Dernière étape validée :** P41 — Validation de séquence temporelle (`bf760fe`) : `resolve_update_time(last_up, pdp_step, ts)` dans `src/time_seq.rs` retourne `ResolvedTime { at, elapsed, steps_elapsed, step_offset }` ; `Timestamp::Now` résolu via l'horloge système (horloge avant epoch → 0), `Timestamp::At(t)` direct ; rejets avec `Error::InvalidTimestamp` si `at <= last_up`, hors plage `time_t` native, ou overflow de `at - last_up` ; `RrdState::resolve_time` délègue dans `src/reader.rs` ; 16 tests unitaires + 11 tests d'intégration `tests/integration/p41_time_validation.rs` (avant/égal/après `last_up`, frontières de seconde/pas, saut temporel, overflow, `step=0`, plage 32 bits) ; 142 tests unitaires + 45 intégration OK, clippy/fmt OK ; couverture combinée 100 % lignes/branches (production, ADR-013) ; mutation 227 tués / 3 équivalents (ADR-012) / 36 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P42`
- **Prochaine action :** présenter le périmètre de P42 (calcul des PDP pour GAUGE et DERIVE : formule selon le type DS, heartbeat, min/max, intervalles partiels, comparaison différentielle avec l'oracle) avant tout travail.
