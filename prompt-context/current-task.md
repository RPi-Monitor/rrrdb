# Tâche courante

- **Étape active :** P21 — Valider les spécifications RRA (`PLAN.md`)
- **État :** P20 terminée et clôturée (`VALIDÉ P20` reçu) ; P21 en attente de `DÉMARRE P21`
- **Dernière étape validée :** P20 — règles de validation DS dérivées de l'oracle rrdtool 1.11.0 et committées (`a269b54`) : nom 1..=19 cars `[a-zA-Z0-9_-]`, heartbeat > 0, min < max strict, bornes non NaN, `FromStr for DsType` rejetant les types hors V1 (`UnsupportedDsType`, ADR-003) ; 22 tests OK, fmt/clippy OK, couverture 100 % lignes sur `api.rs`, mutation 96,2 %.
- **En attente de l'utilisateur :** `DÉMARRE P21`
- **Prochaine action :** présenter le périmètre de P21 (validation RRA : fonction, `xff`, `steps`, `rows`, compatibilité avec le pas de base, tailles et débordements arithmétiques) avant tout travail.
