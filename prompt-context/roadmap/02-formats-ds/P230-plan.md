# P230 — Matrice différentielle par type

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P230 — Matrice différentielle par type

Étendre la suite P50 : chaque nouveau type × {première update, `U`,
heartbeat dépassé, min/max, wrap/reset le cas échéant, pas partiels, saut
temporel}. **Acceptation :** chaque différence est corrigée ou reliée à une
différence explicitement acceptée et documentée (nouvel ADR si besoin).

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
