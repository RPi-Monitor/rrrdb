# P213 — `DCOUNTER`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P213 — `DCOUNTER`

Comme `COUNTER` mais wrap géré en double précision (P200) : compteurs
au-delà de 2^53, perte de précision et frontières associées testées
explicitement contre l'oracle.

## Jalon 11 — `COMPUTE` (seul vrai chantier format)

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
