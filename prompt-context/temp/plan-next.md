# Plan next — formats de stockage RRD manquants (extension V1)

Étape suivante après `PLAN.md` (jalons 0–8). Même règle de conduite que `PLAN.md` :
une étape à la fois, `PREPARE` → `DEMARRE Pxxx` → `COMMIT` → tests → `VALIDÉ Pxxx`,
objectifs de couverture/mutation de `STRATEGIE_TESTS.md` inchangés.

## Constat de départ (vérifié dans le code, pas dans les souvenirs)

- Types DS portés en V1 : `GAUGE` et `DERIVE` (ADR-003, `src/api.rs:43-48`).
  Les autres types documentés sont rejetés explicitement
  (`Error::UnsupportedDsType`), jamais traités comme `GAUGE`.
- Fonctions de consolidation portées : les quatre lues par `javascriptrrd`
  (`AVERAGE`, `MIN`, `MAX`, `LAST` — `src/api.rs:79-88`, consolidation dans
  `src/rra.rs`, tests différentiels P44/P45/P50). **Les CF ne sont donc pas le manque.**
- Manque réel : cinq types DS — `COUNTER`, `ABSOLUTE`, `DCOUNTER`, `DDERIVE`,
  `COMPUTE` — dont le contrat d'extension est déjà figé par P22 :
  sémantique PDP testée + comparaison différentielle contre l'oracle `rrdtool`
  avant acceptation, et seul changement d'API autorisé = ajout d'un variant
  à l'enum `DsType` (`src/api.rs:22-41`).
- Les templates embarqués de RPi-Monitor n'utilisent aucun de ces types
  (`INVENTAIRE_P00.md`) : l'extension sert la complétude du format, pas un
  consommateur actuel. C'est un choix à assumer en P201, pas un bug.

## Jalon 9 — cadrage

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
stockage + comportement lecteur) dans `prompt-context/temp/P200-semantique-ds.md`.
**Acceptation humaine :** l'utilisateur valide le tableau et la liste des types retenus.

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

### P210 — `ABSOLUTE`

Implémenter la sémantique figée en P200 (formule exacte tranchée par sonde
oracle, pas recopiée du commentaire `src/api.rs`). Cas obligatoires :
première valeur, `U` avant/après, valeur décroissante, heartbeat, bornes.

### P211 — `DDERIVE`

Comme `DERIVE` (déjà porté) mais arithmétique en double précision selon
P200 : valeurs fractionnaires et négatives, `last_ds` absent (`"U"`) ou
illisible → PDP unknown, comme le chemin `DERIVE` existant.

### P212 — `COUNTER`

Rate `(v − v_prev) / Δt` avec détection de wrap entier : seuil 32/64 bits,
hypothèse « décroissance = wrap ou reset » et valeur de première mise à jour,
tous figés par les sondes P200. Arithmétique protégée contre tout
overflow/panic (garde explicite, comportement aligné oracle).

**Tests :** wrap 32 bits, wrap 64 bits, reset, stagnation (rate 0), `U` intercalé.

### P213 — `DCOUNTER`

Comme `COUNTER` mais wrap géré en double précision (P200) : compteurs
au-delà de 2^53, perte de précision et frontières associées testées
explicitement contre l'oracle.

## Jalon 11 — `COMPUTE` (seul vrai chantier format)

### P220 — Spike stockage et API de `COMPUTE`, avant tout code de calcul

**But :** établir où l'expression RPN est stockée dans le fichier RRD
(probes oracle + lecture du format amont ; `ds_def` seul ne suffit visiblement
pas) et comment `rrdtool create` la reçoit.

**Critère d'arrêt :** si le stockage n'est pas compatible avec le reste du
crate (taille de fichier, lecteur cible), `COMPUTE` est reporté par décision
écrite plutôt qu'implémenté de façon bancale.

Si le spike conclut : proposer l'API typée (expression validée contre les
noms des autres DS du même fichier, auto-référence et cycles rejetés à la
validation, opérateurs limités à ceux sondés) et la soumettre à validation
humaine **avant** P221.

### P221 — Implémenter `COMPUTE`

Évaluation PDP du même pas à partir des PDP des autres DS, propagation `U`
selon la sémantique sondée en P200, erreurs structurées sur toute expression
invalide. **Tests :** différentiels oracle par opérateur retenu, expressions
invalides rejetées à la validation, `U` propagés, ordre des DS sans effet.

## Jalon 12 — preuves transverses

### P230 — Matrice différentielle par type

Étendre la suite P50 : chaque nouveau type × {première update, `U`,
heartbeat dépassé, min/max, wrap/reset le cas échéant, pas partiels, saut
temporel}. **Acceptation :** chaque différence est corrigée ou reliée à une
différence explicitement acceptée et documentée (nouvel ADR si besoin).

### P231 — Vérifier avec le lecteur `javascriptrrd`

Fichiers produits par le crate avec chaque nouveau type : parcours de
lecture complet du lecteur cible (modèle P51). Si le lecteur ignore `dst`
proprement, le documenter comme différence acceptée ; s'il rejette,
décision humaine séparée (le périmètre RPi-Monitor n'utilise aucun de ces
types, cf. `INVENTAIRE_P00.md`).

### P232 — Lire et mettre à jour des fichiers étrangers

Le reader accepte des fichiers oracle des nouveaux types (aujourd'hui
rejetés : `src/reader.rs`, test `COUNTER` en `UnsupportedDsType` à réécrire)
et `update` bout-en-bout par type, avec les invariants d'intégrité de P46
inchangés.

## Jalon 13 — durcissement et clôture

### P240 — Propriétés, fuzz, couverture, mutation

Invariants spécifiques par type (ex. rate `COUNTER` jamais négatif hors cas
sondé, arithmétique wrap sans panic sur entrées hostiles) en tests de
propriétés P70 ; targets fuzz existants étendus aux nouveaux types ;
couverture 100 % des branches nouvelles et campagne de mutation sans
survivant non trié, selon `STRATEGIE_TESTS.md`.

### P241 — Documentation et promotion du présent plan

ADR(s) des étapes, contrat d'extension `src/api.rs` mis à jour (tableau de
sémantiques figées remplaçant le résumé P22), limites de types supportés
dans `docs/` et le README. Puis, sur validation humaine : intégrer ce plan
dans `prompt-context/PLAN.md` comme jalon suivant et supprimer ce fichier
`temp/` devenu historique.

**Acceptation globale :** chaque type retenu en P201 est créé, lu, mis à jour
et relu de façon différentiellement prouvée contre `rrdtool`, avec le
comportement du lecteur cible documenté.
