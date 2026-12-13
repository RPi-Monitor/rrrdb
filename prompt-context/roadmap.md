# Roadmap de développement

Ce fichier est la source unique du suivi des étapes à venir. Les plans détaillés sont dans `roadmap/`, un fichier par étape; les informations nécessaires aux étapes sont conservées dans la roadmap et ces plans.

## Étape en cours

- **P100 — Revoir le premier point de l’audit Ponytail** : [plan P100](roadmap/01-ponytail-audit/P100-plan-reader-extremes.md)
- **État :** à préparer. La réorganisation R00 est en cours de vérification ; après sa validation, P100 sera la prochaine étape à préparer.
- **Dernière étape de développement validée :** P72 (2026-12-10). L’ordre est volontairement révisé : l’audit Ponytail passe avant P73.

Une étape reste listée jusqu’à sa validation explicite (`VALIDÉ Pxxx`). Après validation, son entrée est retirée de cette roadmap; son plan détaillé est conservé comme historique. La prochaine entrée devient alors l’étape en cours. Les étapes peuvent être reportées ou classées sans action après décision humaine, sans appliquer automatiquement toutes les propositions d’un audit.

## 1. Revue des points de l’audit Ponytail

Les identifiants P100–P121 suivent l’ordre des 22 points numérotés de l’audit Ponytail. Chaque plan contient le résumé utile du constat et les vérifications à faire; les observations secondaires sont rattachées aux plans concernés.

| Étape | Point | Plan |
|---|---:|---|
| **P100** | **1** | [Extrêmes de `pdp_step` et `last_up`](roadmap/01-ponytail-audit/P100-plan-reader-extremes.md) |
| P101 | 2 | [Lecture de fichiers sans limite de taille](roadmap/01-ponytail-audit/P101-plan-bounded-file-reads.md) |
| P102 | 3 | [Sémantique DERIVE divergente](roadmap/01-ponytail-audit/P102-plan-derive-semantics.md) |
| P103 | 4 | [Métadonnées perdues lors du renommage atomique](roadmap/01-ponytail-audit/P103-plan-preserve-file-metadata.md) |
| P104 | 5 | [Course lors de `create(overwrite=false)`](roadmap/01-ponytail-audit/P104-plan-create-no-replace-race.md) |
| P105 | 6 | [Désaccord sur les licences](roadmap/01-ponytail-audit/P105-plan-licensing.md) |
| P106 | 7 | [Writer public `write_skeleton`](roadmap/01-ponytail-audit/P106-plan-remove-skeleton-writer.md) |
| P107 | 8 | [Mémoire et E/S proportionnelles au fichier](roadmap/01-ponytail-audit/P107-plan-bound-update-memory-io.md) |
| P108 | 9 | [Mises à jour concurrentes et contrat mono-writer](roadmap/01-ponytail-audit/P108-plan-serialize-updates.md) |
| P109 | 10 | [CI absente et environnement non épinglé](roadmap/01-ponytail-audit/P109-plan-reproducible-ci.md) |
| P110 | 11 | [Fixtures oracle vérifiées seulement par existence](roadmap/01-ponytail-audit/P110-plan-exercise-fixtures.md) |
| P111 | 12 | [Fuzzing difficile à lancer et résolution temporelle non fuzzée](roadmap/01-ponytail-audit/P111-plan-fuzz-reader-time-resolution.md) |
| P112 | 13 | [Erreurs d’invariant classées comme erreurs d’entrée](roadmap/01-ponytail-audit/P112-plan-internal-error-kinds.md) |
| P113 | 14 | [Nommage des fichiers temporaires](roadmap/01-ponytail-audit/P113-plan-safe-temp-paths.md) |
| P114 | 15 | [Validation des noms DS et de `last_up_usec`](roadmap/01-ponytail-audit/P114-plan-validate-reader-ds-fields.md) |
| P115 | 16 | [Compteurs de préparation forgés](roadmap/01-ponytail-audit/P115-plan-validate-prep-counters.md) |
| P116 | 17 | [Horodatages pré-epoch](roadmap/01-ponytail-audit/P116-plan-pre-epoch-updates.md) |
| P117 | 18 | [Option `--skip-docker` et rapports](roadmap/01-ponytail-audit/P117-plan-skip-reports-flag.md) |
| P118 | 19 | [Helpers de tests dupliqués et répertoires temporaires](roadmap/01-ponytail-audit/P118-plan-consolidate-test-helpers.md) |
| P119 | 20 | [Plage native de `heartbeat` sur 32 bits](roadmap/01-ponytail-audit/P119-plan-heartbeat-native-range.md) |
| P120 | 21 | [Fsync du répertoire parent](roadmap/01-ponytail-audit/P120-plan-parent-directory-fsync.md) |
| P121 | 22 | [Branches de tests 32 bits et CI](roadmap/01-ponytail-audit/P121-plan-32-bit-tests-in-ci.md) |

## 2. Formats DS manquants

Les plans P200–P241 définissent l’extension des formats DS. Leur contexte commun et le contrat P22 sont résumés dans le [README de phase](roadmap/02-formats-ds/README.md).

| Étape | Plan |
|---|---|
| P200 | [Cartographier et sonder les sémantiques DS](roadmap/02-formats-ds/P200-plan.md) |
| P201 | [Décider le périmètre et ajouter les types à l’API](roadmap/02-formats-ds/P201-plan.md) |
| P210 | [Implémenter ABSOLUTE](roadmap/02-formats-ds/P210-plan.md) |
| P211 | [Implémenter DDERIVE](roadmap/02-formats-ds/P211-plan.md) |
| P212 | [Implémenter COUNTER](roadmap/02-formats-ds/P212-plan.md) |
| P213 | [Implémenter DCOUNTER](roadmap/02-formats-ds/P213-plan.md) |
| P220 | [Étudier le stockage et l’API de COMPUTE](roadmap/02-formats-ds/P220-plan.md) |
| P221 | [Implémenter COMPUTE](roadmap/02-formats-ds/P221-plan.md) |
| P230 | [Matrice différentielle par type](roadmap/02-formats-ds/P230-plan.md) |
| P231 | [Compatibilité avec `javascriptrrd`](roadmap/02-formats-ds/P231-plan.md) |
| P232 | [Lire et mettre à jour des fichiers étrangers](roadmap/02-formats-ds/P232-plan.md) |
| P240 | [Propriétés, fuzzing, couverture et mutation](roadmap/02-formats-ds/P240-plan.md) |
| P241 | [Documentation et clôture des plans DS](roadmap/02-formats-ds/P241-plan.md) |

## 3. Étapes restantes du plan initial

Seules les étapes encore ouvertes après la validation de P72 sont reprises ici : P73, P80, P81, P82 et P90.

| Étape | Plan |
|---|---|
| P73 | [Performance minimale](roadmap/03-fin-plan-initial/P73-plan.md) |
| P80 | [Documentation et API](roadmap/03-fin-plan-initial/P80-plan.md) |
| P81 | [CI et règles de protection](roadmap/03-fin-plan-initial/P81-plan.md) |
| P82 | [Revue finale avec l’humain](roadmap/03-fin-plan-initial/P82-plan.md) |
| P90 | [Build et paquet reproductibles](roadmap/03-fin-plan-initial/P90-plan.md) |
