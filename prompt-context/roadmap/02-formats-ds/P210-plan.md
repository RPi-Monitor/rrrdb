# P210 — `ABSOLUTE`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P210 — `ABSOLUTE`

Implémenter la sémantique figée en P200 (formule exacte tranchée par sonde
oracle, pas recopiée du commentaire `src/api.rs`). Cas obligatoires :
première valeur, `U` avant/après, valeur décroissante, heartbeat, bornes.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
