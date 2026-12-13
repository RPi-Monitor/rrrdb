# P221 — Implémenter `COMPUTE`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P221 — Implémenter `COMPUTE`

Évaluation PDP du même pas à partir des PDP des autres DS, propagation `U`
selon la sémantique sondée en P200, erreurs structurées sur toute expression
invalide. **Tests :** différentiels oracle par opérateur retenu, expressions
invalides rejetées à la validation, `U` propagés, ordre des DS sans effet.

## Jalon 12 — preuves transverses

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
