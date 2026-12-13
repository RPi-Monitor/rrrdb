# P212 — `COUNTER`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P212 — `COUNTER`

Rate `(v − v_prev) / Δt` avec détection de wrap entier : seuil 32/64 bits,
hypothèse « décroissance = wrap ou reset » et valeur de première mise à jour,
tous figés par les sondes P200. Arithmétique protégée contre tout
overflow/panic (garde explicite, comportement aligné oracle).

**Tests :** wrap 32 bits, wrap 64 bits, reset, stagnation (rate 0), `U` intercalé.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
