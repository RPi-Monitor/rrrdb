# P232 — Lire et mettre à jour des fichiers étrangers

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P232 — Lire et mettre à jour des fichiers étrangers

Le reader accepte des fichiers oracle des nouveaux types (aujourd'hui
rejetés : `src/reader.rs`, test `COUNTER` en `UnsupportedDsType` à réécrire)
et `update` bout-en-bout par type, avec les invariants d'intégrité de P46
inchangés.

## Jalon 13 — durcissement et clôture

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
