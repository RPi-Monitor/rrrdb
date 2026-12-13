# P241 — Documentation et clôture de l’extension DS

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P241 — Documentation et clôture de l’extension DS

Mettre à jour les ADR, le contrat d'extension dans `src/api.rs` (tableau des sémantiques figées remplaçant le résumé P22), les limites de types supportés dans `docs/` et le README. La roadmap reste la source unique de suivi; après validation de chaque étape, son entrée est retirée et son plan détaillé est conservé comme historique.

**Acceptation globale :** chaque type retenu en P201 est créé, lu, mis à jour
et relu de façon différentiellement prouvée contre `rrdtool`, avec le
comportement du lecteur cible documenté.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
