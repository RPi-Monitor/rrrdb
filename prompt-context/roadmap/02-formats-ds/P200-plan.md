# P200 — Cartographier les formats manquants et re-dériver leurs sémantiques par sondes oracle

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P200 — Cartographier les formats manquants et re-dériver leurs sémantiques par sondes oracle

**But :** ne coder aucun type d'après le tableau résumé de `src/api.rs:30-36`
(indicatif ; ex. `ABSOLUTE` y est noté `rate = (v − v_prev) / Δt`, à confirmer —
la documentation amont et l'oracle font foi, pas ce commentaire).

Travail limité à :

- pour chaque type manquant (`COUNTER`, `ABSOLUTE`, `DCOUNTER`, `DDERIVE`,
  `COMPUTE`) : sémantique PDP documentée (doc `rrdcreate` amont) **et** sondes
  contre l'oracle `rrdtool` couvrant au minimum : première valeur, valeur `U`,
  valeur décroissante / reset de compteur, wrap 32/64 bits, heartbeat dépassé,
  bornes min/max, pas partiels, saut temporel ;
- stockage dans le fichier : comment chaque type est écrit (`dst[20]`) et,
  pour `COMPUTE`, où vit l'expression RPN dans le format ;
- comportement du lecteur cible sur des fichiers étrangers utilisant ces
  types (il ignore `dst` ? il expose le type ? il rejette ?) — à relever dans
  `rrdFile.js` vendored, pas à deviner ;
- trancher les CF exotiques Holt-Winters (`HWPREDICT`, `SEASONAL`,
  `DEVPREDICT`, `FAILURES`) : hors périmètre sauf décision contraire
  (le lecteur cible ne les lit pas, `rrdFile.js:29` ; layout saisonnier
  différent). Leur rejet explicite actuel reste la référence.

**Livrable :** tableau par type (sémantique figée + cas limites sondés +
stockage + comportement lecteur) dans `prompt-context/roadmap/02-formats-ds/P200-semantique-ds.md`.
**Acceptation humaine :** l'utilisateur valide le tableau et la liste des types retenus.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
