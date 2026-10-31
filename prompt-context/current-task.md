# Tâche courante

- **Étape active :** P11 — Définir les types publics et les erreurs (`PLAN.md`)
- **État :** P10 terminée et clôturée (`VALIDÉ P10` reçu) ; P11 en attente de `DÉMARRE P11`
- **Dernière étape validée :** P10 — crate minimal commité en 4 commits atomiques : toolchain épinglée 1.97.1 + test de fumée (`19c215c`), rapports HTML couverture/mutation via `scripts/generate-reports.sh` (`d0c45d2`), commandes vérifiées + règle de langue dans les docs de pilotage (`45279dd`), commentaires anglais (`9df32d2`). Contrôles : fmt/clippy/test OK ; rapports HTML générés (mutation 95,1 %, 4 survivants du prototype P02 à trier en P30+).
- **En attente de l'utilisateur :** `DÉMARRE P11`
- **Prochaine action :** présenter le périmètre de P11 (API publique typée : `CreateSpec`, `DataSourceSpec`, `ArchiveSpec`, `UpdateValue`, `Timestamp`, énumération `Error`) avant tout travail.
