# Plan de développement détaillé

Ce document est un plan d'exécution, pas une instruction de tout développer en une fois. Chaque ligne d'étape est une unité de travail qui doit pouvoir être lue, comprise, testée et acceptée avant de poursuivre.

## Règle de conduite : une étape, une validation

Pour chaque sous-étape :

1. Présenter l'objectif, les fichiers qui seront créés/modifiés et la façon de vérifier le résultat.
2. N'effectuer que cette sous-étape.
3. Exécuter les tests pertinents et présenter les résultats ainsi que le diff.
4. Expliquer les choix en langage clair, les limites et les éventuels écarts.
5. Attendre une réponse explicite de l'utilisateur (`VALIDÉ Pxx`) avant de démarrer l'étape suivante.

Si un critère échoue, la tâche reste ouverte. Il faut corriger ou revenir sur la décision précédente plutôt que de passer à l'étape suivante. Un changement de conception exige une décision explicite et une mise à jour des documents.

## Jalon 0 — contrat et faisabilité

### P00 — Établir l'inventaire de référence

**But :** figer le comportement observé dans la version de RPi-Monitor ciblée.

Travail limité à :

- relever les arguments réellement transmis à `RRDs::create` et `RRDs::update` ;
- relever les sources de données, types DS et définitions RRA fournis par les configurations prises en charge ;
- identifier comment la valeur numérique, la valeur inconnue (`U`) et l'horodatage sont construits ;
- consigner versions de RPi-Monitor, RRDtool et lecteur JavaScript utilisées dans le test de référence.

**Livrable :** inventaire documenté, exemples de commandes équivalentes et liste des cas encore inconnus.  
**Acceptation humaine :** l'utilisateur confirme que l'inventaire représente le périmètre visé.

### P01 — Décider ce que « natif » et « compatible » veulent dire

**But :** éviter de développer un moteur qui ne peut pas remplacer le stockage existant.

Décisions à valider :

- format RRD standard compatible en lecture/écriture, ou format privé ;
- versions de RRDtool et navigateurs/lecteurs à supporter ;
- types DS requis en première version ;
- création sur disque uniquement ;
- politique en cas de fichier existant ou corrompu ;
- système cible : Linux/Raspberry Pi en priorité, ou multi-plateforme dès le départ.

**Recommandation :** choisir la compatibilité RRD standard et garder `rrdtool` seulement comme oracle de test. Si cette compatibilité est impérative, le format privé n'est pas une solution de remplacement.

**Acceptation humaine :** décision écrite et périmètre de la première version gelé.

### P02 — Prototype « go/no-go » du format

**But :** prouver à coût réduit que le format de fichier standard peut être implémenté proprement en Rust.

Le prototype ne doit faire qu'une chose : écrire le squelette minimal d'un fichier RRD versionné, puis faire vérifier son acceptation par les outils consommateurs choisis. Il n'a pas encore besoin de réaliser des mises à jour correctes.

Vérifications :

- le fichier est reconnu par la version cible de `rrdtool` ;
- les métadonnées peuvent être inspectées sans erreur ;
- un lecteur RRD représentatif de RPi-Monitor ne rejette pas le fichier ;
- la documentation du format et les dépendances à la version sont recensées.

**Critère d'arrêt :** si cette preuve échoue, ne pas lancer l'implémentation du moteur complet. Expliquer le blocage, comparer les options et demander une décision humaine.

## Jalon 1 — socle de développement

### P10 — Créer le crate minimal

Créer `Cargo.toml`, `src/lib.rs`, la structure de tests et le README technique. Configurer les commandes `fmt`, `clippy`, `test`, couverture et mutation, sans encore implémenter de logique RRD.

**Tests :** compilation du crate et un test de fumée.  
**Acceptation :** structure simple et reproductible, aucune dépendance d'exécution à `librrd` ou à la commande `rrdtool`.

### P11 — Définir les types publics et les erreurs

Proposer une API de haut niveau avant d'en implémenter les algorithmes, par exemple :

- `CreateSpec` : chemin, horodatage de départ, pas de base, sources de données et archives ;
- `DataSourceSpec` : nom, type, heartbeat, min/max ;
- `ArchiveSpec` : fonction de consolidation, `xff`, nombre de pas consolidés et nombre de lignes ;
- `UpdateValue` : valeur connue ou inconnue ;
- `Timestamp` : temps courant ou horodatage explicite, si ce dernier est dans le contrat retenu ;
- une énumération `Error` stable, avec erreurs de validation et d'E/S séparées.

Ce sont des propositions de design, pas un engagement sur les noms : demander une validation humaine avant de les figer.

**Tests :** tests des valeurs, des erreurs et de la validation des invariants de l'API, sans écriture de fichier.

### P12 — Préparer les données de référence

Établir un petit corpus de cas contrôlés que le `rrdtool` de référence peut traiter : création minimale, plusieurs DS, `U`, mesures numériques, horodatages limites et archives.

Les résultats de référence doivent être stockés dans des fixtures textuelles/manifestes quand c'est possible : sorties de `rrdtool info`, `rrdtool dump`, métadonnées et résultats de fetch, ainsi que version de l'outil et paramètres employés. Les fichiers binaires ne doivent pas devenir des golden files fragiles sans raison.

**Acceptation :** une autre personne peut régénérer le corpus avec les instructions documentées.

## Jalon 2 — définition et validation des paramètres

### P20 — Valider les spécifications DS

Implémenter uniquement les règles de validation DS requises par le périmètre : noms, unicité, type autorisé, heartbeat et bornes min/max. Les contraintes exactes doivent être dérivées de la documentation amont et des cas de RPi-Monitor, pas inventées.

**Tests :** cas valides, champs vides, doublons, limites, ordre des bornes, valeur inconnue et erreur structurée attendue.

### P21 — Valider les spécifications RRA

Implémenter uniquement la validation des archives : fonction, `xff`, `steps`, `rows`, compatibilité avec le pas de base, calcul de tailles et débordements arithmétiques.

**Tests :** valeurs minimales/maximales, valeurs nulles interdites, overflow, archives répétées et mélanges valides/invalides.

### P22 — Définir le parseur d'entrée d'update

Caractériser puis coder le parsing des valeurs envoyées par le chemin RPi-Monitor : nombre, inconnu `U`, mauvais format, nombre de valeurs différent du nombre de DS, séparateurs, valeurs non finies si elles peuvent apparaître, espaces et erreurs de conversion.

**Important :** la conversion de valeurs de l'application vers `U` doit reproduire le comportement réel de RPi-Monitor. Le parseur ne doit pas convertir silencieusement toute entrée invalide en zéro.

**Tests :** une entrée et un résultat attendu par cas, incluant les erreurs.

## Jalon 3 — format et opération `create`

### P30 — Modéliser le format RRD en types Rust privés

Implémenter les structures de représentation du format et les conversions numériques/endianess exigées par la version visée. Chaque structure doit être reliée à une référence documentaire ou à un test de référence. Éviter de recopier le code source de l'implémentation amont ; coder à partir du contrat documenté et des observations.

**Tests :** tailles, encodage/décodage aller-retour, valeurs limites et octets attendus pour des structures minimales.

### P31 — Écrire un fichier minimal

Écrire l'en-tête et les structures minimales nécessaires au fichier retenu. Aucun calcul de mise à jour n'est ajouté à cette étape.

**Tests :** comparaison des métadonnées avec l'oracle, fichier tronqué, erreurs d'écriture et contrôle des tailles calculées.

### P32 — Implémenter `create` pour un cas minimal

Prendre un `CreateSpec` déjà validé et créer le plus petit fichier qui comprend une seule DS et une seule RRA prise en charge.

**Tests :** création réussie, inspection externe, chemin absent/inaccessible, fichier existant, création partielle interrompue et absence de fuite de fichier temporaire.

### P33 — Étendre `create` aux DS/RRA du périmètre RPi-Monitor

Étendre le cas minimal aux définitions rencontrées dans le corpus réel. Dans le code inspecté, les RRA sont construites autour de `AVERAGE` et de différents multiplicateurs de pas et nombres de lignes ; ces valeurs doivent venir de l'inventaire P00, pas être codées en dur sans justification.

**Tests :** une fixture par famille de configuration retenue et comparaison des métadonnées avec la référence.

### P34 — Sécuriser la création

Ajouter la gestion des limites de taille, les vérifications des conversions, la politique de remplacement, la stratégie de fichier temporaire/renommage si nécessaire et les erreurs d'E/S reproductibles.

**Tests :** erreurs injectées ou simulées, répertoire non accessible, disque plein simulé si possible, dépassement de taille et absence d'état final partiellement valide.

## Jalon 4 — opération `update`

### P40 — Implémenter la lecture et la validation de l'état d'un RRD

Lire les champs nécessaires à une mise à jour et refuser proprement les fichiers non reconnus, incomplets ou incompatibles avec la version du format prise en charge.

**Tests :** fichiers valides, mauvais magic/version, header incomplet, indices invalides, longueur incorrecte et fichier tronqué à chaque frontière de structure.

### P41 — Implémenter la validation de séquence temporelle

Traiter l'heure courante ou le temps explicite prévu par le contrat, les temps égaux ou antérieurs au dernier update, les dépassements d'entiers et les frontières d'alignement sur le `step`.

**Tests :** avant/égal/après le dernier update, frontière de seconde, frontière de pas, saut temporel et valeur hors plage.

### P42 — Implémenter les Primary Data Points (PDP)

Coder le calcul des PDP pour les types DS inclus dans la version 1. La formule dépend du type DS et des mises à jour antérieures : ne pas traiter tous les types comme un simple `GAUGE`.

**Tests :** entrée numérique, valeur `U`, heartbeat respecté ou dépassé, min/max, intervalles partiels et valeurs aux frontières. Comparaison différentielle avec l'oracle.

### P43 — Implémenter la sémantique `UNKNOWN`

S'assurer que `U` est une valeur inconnue interne, et non zéro. Tester la propagation des inconnues, les limites de heartbeat, les premières mises à jour et les intervalles sans données.

**Tests :** table de décision exhaustive des cas inconnus du périmètre, avec assertions sur l'état résultant et les erreurs.

### P44 — Implémenter l'actualisation des RRA

Mettre à jour les archives et leurs pointeurs circulaires : consolidation, `xff`, nombre de PDPs requis, retour au début du ring, périodes manquantes et conservation du nombre de lignes défini.

**Tests :** un pas, plusieurs pas, exactement à la frontière d'une archive, franchissement de fin de ring, saut dans le temps, `U` et valeurs numériques mélangées.

### P45 — Exposer `update` de bout en bout

Connecter parsing, règles temporelles, PDP, RRA et écriture du fichier pour le contrat défini par P00/P01.

**Tests :** scénarios complets, erreurs sans corruption du fichier et comparaison entre état avant/après et oracle.

### P46 — Garantir l'intégrité en cas d'échec

Définir et tester la stratégie en cas d'erreur au cours d'une mise à jour : éviter un fichier à moitié écrit ou un pointeur avancé sans ses données correspondantes. Documenter les limites de garanties en cas de coupure électrique.

**Tests :** erreurs injectées à chaque phase d'écriture, fichier lisible après erreur selon la garantie choisie et tests de reprise.

## Jalon 5 — preuve de compatibilité

### P50 — Tests différentiels systématiques

Pour chaque fixture, appliquer la même séquence d'opérations à RRDtool de référence et au crate, puis comparer les résultats observables. Comparer les métadonnées et les valeurs consolidées, pas seulement l'égalité binaire si le format contient des champs non déterministes.

Cas obligatoires :

- création de chaque profil de configuration supporté ;
- premières mises à jour ;
- plusieurs sources de données ;
- valeur inconnue ;
- heartbeat, min/max et frontières temporelles ;
- plusieurs RRA et rotation des anneaux ;
- entrées invalides et fichier existant.

**Acceptation :** chaque différence est soit corrigée, soit reliée à une différence explicitement acceptée et documentée.

### P51 — Vérifier avec le lecteur RPi-Monitor

Ouvrir les fichiers produits par le crate avec la version de `javascriptrrd` visée et exécuter un parcours d'intégration sur les graphes/pages qui consultent les fichiers concernés.

**Acceptation :** le lecteur existant ne requiert aucun changement pour lire les données du périmètre retenu, ou tout changement requis est soumis à une décision séparée.

## Jalon 6 — durcissement

### P60 — Tests de propriétés et génératifs

Ajouter des tests basés sur des propriétés : encodage/décodage cohérent, pointeurs toujours dans les bornes, nombre de lignes conservé, dates ordonnées après une mise à jour valide et invariants de structure. Les propriétés doivent rester spécifiques au modèle RRD, et pas simplement tester que le code ne panique pas.

### P61 — Fuzzing des entrées et fichiers

Fuzzer le parseur, les structures de fichiers et les chemins d'erreur avec des limites de temps/mémoire. Stocker les cas minimaux qui trouvent un bug comme tests de régression.

### P62 — Vérification de la portabilité et des ressources

Tester sur Linux x86_64 et l'architecture ARM64/ARMv7 réellement visée, les permissions, les chemins, les tailles importantes et les accès concurrents selon les garanties retenues.

### P63 — Performance minimale

Mesurer la création et la mise à jour dans un scénario représentatif. Ne faire aucune optimisation avant d'avoir des mesures reproductibles et des tests qui protègent la sémantique.

## Jalon 7 — livraison

### P70 — Finaliser documentation et API

Documenter l'API publique, les erreurs, les versions de format supportées, les types DS/RRA inclus, les limites, les exemples et la procédure de reproduction des tests. Ajouter des exemples qui ne dépendent pas d'un environnement spécial.

### P71 — CI et règles de protection

La CI doit exécuter au minimum : formatage, lint, tests normaux, tests différentiels disponibles, couverture, campagne de mutants, et tests ciblés sur les plateformes prises en charge. Les seuils ne doivent pas pouvoir être abaissés silencieusement.

### P72 — Revue finale avec humain

Présenter : résumé du comportement supporté, rapport de compatibilité, rapports de couverture et mutations, limites connues, changements d'API, risques restants et procédure de retour arrière.

**Aucun remplacement en production ne doit être activé automatiquement.** Une expérimentation de migration doit être un changement distinct, explicite et réversible.

## Structure de dépôt proposée

```text
rrd-rust/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── README.md
├── CONTRIBUTING.md
├── docs/
│   ├── CONTRACT.md
│   ├── FORMAT.md
│   ├── DECISIONS.md
│   └── TESTING.md
├── src/
│   ├── lib.rs
│   ├── error.rs
│   ├── spec.rs
│   ├── validate.rs
│   ├── format/
│   ├── create.rs
│   ├── update/
│   └── io.rs
├── tests/
│   ├── api/
│   ├── differential/
│   └── fixtures/
└── fuzz/
```

Cette structure est indicative. La garder plus petite si les modules ne justifient pas encore de sous-répertoires. Ne pas générer à l'avance des modules vides.

## Convention de commit

Privilégier un commit par sous-étape acceptée, par exemple :

- `docs: freeze RPi-Monitor create/update contract (P00)`
- `test: characterize unknown updates (P22)`
- `feat: validate data-source specification (P20)`

Un commit ne doit pas mêler plusieurs étapes non liées. Toute exception est expliquée dans le résumé de livraison.
