# Tâche courante

- **Étape active :** P12 — Préparer les données de référence (`PLAN.md`)
- **État :** P11 terminée et clôturée (`VALIDÉ P11` reçu) ; P12 en attente de `DÉMARRE P12`
- **Dernière étape validée :** P11 — API publique typée committée (`cc8da81`) : `DsType`, `ConsolidationFunction`, `DataSourceSpec`, `ArchiveSpec`, `CreateSpec` (ADR-005 `overwrite`), `UpdateValue`, `Timestamp`, enum `Error` sans dépendance externe ; validation des invariants de base ; 18 tests OK, fmt/clippy OK, couverture 100 % lignes sur `api.rs`/`error.rs`, mutation 96,0 % (4 survivants du prototype P02 à trier en P30+). Liens de la page de rapports corrigés.
- **En attente de l'utilisateur :** `DÉMARRE P12`
- **Prochaine action :** présenter le périmètre de P12 (corpus de fixtures `rrdtool` : créations, plusieurs DS, `U`, horodatages limites, archives ; manifestes textuels + procédure de régénération documentée) avant tout travail.
