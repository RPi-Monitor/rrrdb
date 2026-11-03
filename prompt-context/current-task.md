# Tâche courante

- **Étape active :** P46 — Garantir l'intégrité en cas d'échec (`PLAN.md`)
- **État :** P45 terminée et validée ; P46 en attente de `DÉMARRE P46`
- **Dernière étape validée :** P45 — Exposer `update` de bout en bout : nouveau module `src/update.rs` avec `pub fn update(path, ts, values)`, `plan_update` (validation temporelle P41 + PDP P42/P43 + poussée RRA P44 + plan d'écriture ; `cur_row` avance avant l'écriture du CDP, conforme à l'oracle rrdtool), `apply_plan_to_bytes` (patch uniquement de `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` et des lignes du ring concernées), `write_bytes_atomic` (fichier temporaire + rename) ; 29 tests unitaires + 21 tests d'intégration `tests/integration/p45_update_e2e.rs` (6 scénarios e2e, 5 erreurs, 10 différentiels oracle `rrdtool` sur x86_64) ; 258 tests unitaires + 112 intégration OK ; clippy/fmt OK ; couverture combinée x86_64+i686 100 % lignes/branches sur le code de production (ADR-013) ; mutation 401 mutants : 356 tués / 5 équivalents (ADR-012 ×3 + ADR-016 ×1 + ADR-017 ×1) / 40 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P46`
- **Prochaine action :** présenter le périmètre de P46 (stratégie d'intégrité en cas d'échec pendant `update` : pas de fichier à moitié écrit ni de pointeur avancé sans ses données ; limites en cas de coupure électrique) avant tout travail.
