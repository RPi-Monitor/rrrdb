# P231 — Vérifier avec le lecteur `javascriptrrd`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P231 — Vérifier avec le lecteur `javascriptrrd`

Fichiers produits par le crate avec chaque nouveau type : parcours de
lecture complet du lecteur cible (modèle P51). Si le lecteur ignore `dst`
proprement, le documenter comme différence acceptée ; s'il rejette,
décision humaine séparée (le périmètre RPi-Monitor n'utilise aucun de ces
types, cf. le README de phase).

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
