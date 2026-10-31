# Tâche courante

- **Étape active :** P22 — Prévoir l'extension des types DS (COUNTER, ABSOLUTE, COMPUTE) (`PLAN.md`)
- **État :** P21 terminée et clôturée (`VALIDÉ P21` reçu) ; P22 en attente de `DÉMARRE P22`
- **Dernière étape validée :** P21 — règles RRA dérivées de l'oracle et committées (`a79e85c`) : `xff ∈ [0,1)`, `steps`/`rows` > 0, `FromStr for ConsolidationFunction`, tailles d'archives vérifiées en `checked` contre l'overflow u64 ; divergence documentée : `xff` NaN rejeté (accepté par l'oracle) ; 25 tests OK, fmt/clippy OK, couverture 100 % lignes sur `api.rs`, mutation 96,2 %.
- **En attente de l'utilisateur :** `DÉMARRE P22`
- **Prochaine action :** présenter le périmètre de P22 (lister les types DS restants avec sémantique PDP, contrat d'extension, place réservée dans l'enum, rejet explicite testé en V1) avant tout travail.
