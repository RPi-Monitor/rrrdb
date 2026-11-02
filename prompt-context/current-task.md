# Tâche courante

- **Étape active :** P45 — Exposer `update` de bout en bout (`PLAN.md`)
- **État :** P44 terminée et validée ; P45 en attente de `DÉMARRE P45`
- **Dernière étape validée :** P44 — Actualisation des RRA : nouveau module `src/rra.rs` avec `accumulate_pdp` (accumulation par CF : AVERAGE=somme, MAX=max, MIN=min, LAST=dernier ; compteurs `CDP_VAL`/`CDP_UNKN_CNT`/`CDP_PDP_CNT`), `consolidate` (xff strict `>`, AVERAGE divise par les PDPs connus), `push_pdps` (pousse N PDPs, consolide à `pdp_cnt`, avance `cur_row` circulairement `(row+1) % row_cnt`, reset du scratch) ; 25 tests unitaires + 23 tests d'intégration `tests/integration/p44_rra_update.rs` (dont 7 différentiels oracle `rrdtool` : pdp_cnt=1, pdp_cnt=3, MAX, U→NaN, ring wrap, saut temporel) ; 235 tests unitaires + 91 intégration OK ; clippy/fmt OK ; `rra.rs` 100 % lignes/branches (373/373 lignes, 14/14 branches, combiné x86_64+i686, ADR-013) ; mutation 332 mutants : 289 tués / 4 équivalents (ADR-012 ×3 + ADR-016 ×1) / 39 non viables.
- **En attente de l'utilisateur :** `DÉMARRE P45`
- **Prochaine action :** présenter le périmètre de P45 (connecter validation temporelle, PDP, RRA et écriture du fichier pour `update` de bout en bout) avant tout travail.
