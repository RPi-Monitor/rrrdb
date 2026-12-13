# P240 — Propriétés, fuzz, couverture, mutation

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P240 — Propriétés, fuzz, couverture, mutation

Invariants spécifiques par type (ex. rate `COUNTER` jamais négatif hors cas
sondé, arithmétique wrap sans panic sur entrées hostiles) en tests de
propriétés P70 ; targets fuzz existants étendus aux nouveaux types ;
couverture 100 % des branches nouvelles et campagne de mutation sans
survivant non trié, selon `STRATEGIE_TESTS.md`.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
