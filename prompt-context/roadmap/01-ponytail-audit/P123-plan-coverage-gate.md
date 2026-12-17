# P123 — Imposer mécaniquement le seuil de couverture combinée à 100 %

**État initial :** à préparer.

## Objectif

La revue 20291127 notait : « aucun seuil de couverture n'est vérifié — le 100 % est affiché, pas imposé ». C'est toujours vrai : `scripts/generate-reports.sh --coverage-only` termine en succès quelles que soient les valeurs mesurées, et le job CI « combined coverage (100% gate) » ne fait qu'exécuter le script. Seuls les mutants ont une porte mécanique (ADR-034, `scripts/check-mutant-triage.sh`).

## Plan de travail

Ajouter un contrôle de porte sur la métrique de référence (ADR-013) : parser le lcov combiné `reports/coverage/lcov.info`, restreindre aux fichiers de production `src/` en excluant les modules `#[cfg(test)]` (STRATEGIE_TESTS.md §2), et échouer si une ligne ou une branche de production n'est pas couverte. Câbler ce contrôle dans `generate-reports.sh` (modes complet et `--coverage-only`) pour que le job CI échoue réellement sous 100 %. Prouver le négatif par un test sur un lcov synthétique sous 100 %.

## Acceptation

`generate-reports.sh` (les deux modes) termine avec un code non nul si la couverture combinée de production est sous 100 % lignes/branches, et 0 à 100 % sur l'état courant du dépôt ; le test négatif prouve que la porte se déclenche. La décision (corriger, reporter ou classer sans action) est validée par l'utilisateur avant de retirer l'étape de `roadmap.md`.
