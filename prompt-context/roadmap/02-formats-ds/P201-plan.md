# P201 — Décider le périmètre et lever le rejet V1 de façon additive

**État initial :** à préparer.

## Objectif

Appliquer le contrat d’extension P22 : sémantique testée et comparaison différentielle avec RRDtool avant acceptation. Une étape porte sur un seul jalon et attend la validation humaine.

## Plan de travail

Contexte commun : voir [le README de cette phase](README.md).

### P201 — Décider le périmètre et lever le rejet V1 de façon additive

**But :** rendre les types retenus acceptables par l'API sans aucun calcul PDP.

Travail limité à :

- nouvel ADR complétant ADR-003 : types retenus, types explicitement écartés
  (avec la raison), conséquence assumée (aucun template RPi-Monitor concerné) ;
- ajout des variants à `DsType` + `as_str`/`FromStr` (seul changement d'API
  autorisé par le contrat P22) ; les types écartés restent rejetés par
  `Error::UnsupportedDsType` ;
- généraliser le wording « in V1 » de l'erreur si la portée a changé
  (`src/error.rs:41`).

**Tests :** parse/affichage de chaque nouveau type, specs valides acceptées,
types écartés toujours rejetés avec erreur structurée. Aucun test de calcul.
**Acceptation humaine :** ADR validé ; l'extension est additive, rien de cassant.

## Jalon 10 — types DS à sémantique PDP dérivée

Chaque étape suit le contrat P22 : sémantique figée en P200, tests unitaires
de classification PDP (`src/pdp.rs`/`src/unknown.rs`) et test différentiel
contre l'oracle dans la même étape. Une étape = un type.

## Acceptation

La décision et le périmètre sont explicités, les critères de vérification sont satisfaits, et l'utilisateur valide l'étape avant son retrait de `roadmap.md`. Une proposition d'audit peut être écartée ou reportée si les éléments recueillis le justifient et si l'utilisateur l'accepte.
