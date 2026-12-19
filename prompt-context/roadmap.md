# Roadmap de développement

Ce fichier est la source unique du suivi des étapes à venir. Les plans détaillés sont dans `roadmap/`, un fichier par étape; les informations nécessaires aux étapes sont conservées dans la roadmap et ces plans.

## Étape en cours

- **P124 — Balayage d’hygiène : commentaires périmés et micro-nettoyages** : [plan P124](roadmap/01-ponytail-audit/P124-plan-comment-hygiene.md)
- **État :** à préparer.
- **Dernière étape validée :** P123 (2026-12-19) ; P121 classée sans action le 2026-12-19.

Une étape reste listée jusqu’à sa validation explicite (`VALIDÉ`) ; son plan détaillé reste comme historique et la suivante devient l’étape en cours. Les étapes peuvent être reportées ou classées sans action après décision humaine.

## 1. Revue des points de l’audit Ponytail

Les identifiants P100–P121 suivent l’ordre des 22 points numérotés de l’audit Ponytail ; P122 clôture la phase par la campagne complète de mutation (ADR-034) ; P123 et P124 ajoutent deux constats restants de la revue 20291127 (porte de couverture mécanique, balayage d’hygiène) ; P125 consacre une étape dédiée à la correction de l’incohérence de `compute_layout` relevée en P124. Chaque plan contient le résumé utile du constat et les vérifications à faire; les observations secondaires sont rattachées aux plans concernés.

| Étape | Point | Plan |
|---|---:|---|
| P124 | — | [Balayage d’hygiène : commentaires périmés et micro-nettoyages](roadmap/01-ponytail-audit/P124-plan-comment-hygiene.md) |
| P125 | — | [Correction de l’incohérence de `compute_layout`](roadmap/01-ponytail-audit/P125-plan-compute-layout.md) |
| P122 | — | [Campagne complète de mutation et clôture Ponytail](roadmap/01-ponytail-audit/P122-plan-full-mutation-campaign.md) |

**Mutation testing :** à chaque étape, seuls les fichiers `src/*.rs` modifiés peuvent être ciblés (`cargo mutants -f <fichiers modifiés>`), afin de garder les itérations rapides. La campagne complète sur tout le crate et la porte de triage sont lancées à la fin de chaque grande phase : en P122, dernière étape de la phase 1 (après P125) ; en P240, avant la clôture documentaire P241, pour la phase 2 ; en P82, avant la livraison P90, pour la phase 3.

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
