# P211 — `DDERIVE`

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P211 — `DDERIVE`

Comme `DERIVE` (déjà porté) mais arithmétique en double précision selon
P200 : valeurs fractionnaires et négatives, `last_ds` absent (`"U"`) ou
illisible → PDP unknown, comme le chemin `DERIVE` existant.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
