# Plan de développement détaillé

Ce document est un plan d'exécution, pas une instruction de tout développer en une fois. Chaque ligne d'étape est une unité de travail qui doit pouvoir être lue, comprise, testée et acceptée avant de poursuivre.

## Règle de conduite : une étape, deux validations (DÉMARRE / VALIDÉ)

Pour chaque sous-étape :

1. **Présentation + DÉMARRE** : l'IA présente l'objectif, les fichiers qui seront créés/modifiés et la façon de vérifier le résultat, puis demande explicitement `DÉMARRE Pxx`. Aucun travail ne commence avant cette autorisation.
2. **Développement** : après `DÉMARRE Pxx`, l'IA effectue la sous-étape. Avant chaque commit, elle explique ce qui a été fait et demande l'accord explicite de l'utilisateur. Les commits sont petits et atomiques (une unité logique par commit).
3. **Tests + VALIDÉ** : l'IA exécute les tests pertinents, présente les résultats ainsi que le diff (contenu du rapport : `STRATEGIE_TESTS.md` §8), explique les choix en langage clair, les limites et les éventuels écarts, puis demande `VALIDÉ Pxx`.
4. **Clôture** : uniquement après `VALIDÉ Pxx`, l'IA met à jour `current-task.md` (étape suivante, état « terminée », dernière étape validée, prochaine action) et consigne les décisions dans `decisions.md` si applicable. La mise à jour de `current-task.md` fait l'objet d'un **commit de clôture dédié et atomique** (un seul fichier, message normalisé `docs: close Pxx in current-task (Pxx)`) ; la réception de `VALIDÉ Pxx` vaut accord pour ce commit précis. Aucune modification de `current-task.md` en dehors de la réception d'un `VALIDÉ Pxx`.

Si un critère échoue, la tâche reste ouverte. Il faut corriger ou revenir sur la décision précédente plutôt que de passer à l'étape suivante. Un changement de conception exige une décision explicite et une mise à jour des documents.

## Jalon 0 — contrat et faisabilité

### P00 — Établir l'inventaire de référence du lecteur cible

**But :** figer ce que le consommateur visé, `javascriptrrd` (version embarquée dans RPi-Monitor 2.13), lit réellement dans un fichier `.rrd`, ainsi que les profils de fichiers servis dans RPi-Monitor.

Travail limité à :

- relever dans le code de `javascriptrrd` les champs lus (magic, version, `magic_float`, `ds_cnt`, `rra_cnt`, `pdp_step`, `ds_def`, `rra_def`, `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr`, données) et les versions de format acceptées (`0001`/`0003`/`0004`) ;
- relever la détection d'endianness et de taille d'entiers natifs via le `magic_float`, et les fonctions de consolidation supportées (AVERAGE, MAXIMUM, MINIMUM, LAST) ;
- relever les profils de fichiers `.rrd` servis par RPi-Monitor : DS (nom, type GAUGE/DERIVE, heartbeat, min/max) et RRA (AVERAGE, `xff`, `steps`, `rows`) des templates embarqués ;
- consigner les versions de référence : `javascriptrrd` embarqué dans RPi-Monitor 2.13, RRDtool (oracle de test, version système Debian) ;
- identifier les cas encore inconnus (champs ignorés par le lecteur, tolérance aux valeurs inconnues, etc.).

**Livrable :** inventaire documenté dans `INVENTAIRE_P00.md`, avec les références de code précises.  
**Acceptation humaine :** l'utilisateur confirme que l'inventaire représente le périmètre du lecteur visé.

### P01 — Décider ce que « natif » et « compatible » veulent dire

**But :** éviter de développer un moteur dont le fichier produit ne serait pas lisible par le consommateur visé.

Décisions à valider :

- format RRD standard compatible en lecture/écriture, ou format privé ;
- versions de RRDtool (oracle) et de `javascriptrrd` à supporter ;
- types DS requis en première version ;
- écriture sur disque uniquement ;
- politique en cas de fichier existant ou corrompu ;
- système cible : Linux/Raspberry Pi en priorité, ou multi-plateforme dès le départ ;
- architectures cibles (armhf, arm64, x86_64) : le format RRD reprend la disposition mémoire C native (taille de `long`, alignement, endianness), un fichier armhf n'a donc pas le même layout qu'un fichier arm64 ;
- forme du livrable : bibliothèque pure, API typée, sans pont vers un langage appelant.

**Recommandation :** choisir la compatibilité RRD standard et garder `rrdtool` seulement comme oracle de test. Si cette compatibilité est impérative, le format privé n'est pas une solution de remplacement.

**Acceptation humaine :** décision écrite et périmètre de la première version gelé.

### P02 — Prototype « go/no-go » du format

**But :** prouver à coût réduit que le format de fichier standard peut être implémenté proprement en Rust.

Le prototype ne doit faire qu'une chose : écrire le squelette minimal d'un fichier RRD versionné, puis faire vérifier son acceptation par les outils consommateurs choisis. Il n'a pas encore besoin de réaliser des mises à jour correctes.

Vérifications, faites sur chaque architecture cible retenue en P01 et pas seulement sur la machine de développement :

- le fichier est reconnu par la version cible de `rrdtool` ;
- les métadonnées peuvent être inspectées sans erreur ;
- le lecteur `javascriptrrd` ne rejette pas le fichier ;
- la documentation du format et les dépendances à la version sont recensées.

**Critère d'arrêt :** si cette preuve échoue, ne pas lancer l'implémentation du moteur complet. Expliquer le blocage, comparer les options et demander une décision humaine.

## Jalon 1 — socle de développement

### P10 — Créer le crate minimal

Créer `Cargo.toml`, `src/lib.rs`, la structure de tests et le README technique. Configurer les commandes `fmt`, `clippy`, `test`, couverture et mutation, sans encore implémenter de logique RRD.

**Tests :** compilation du crate et un test de fumée.  
**Acceptation :** structure simple et reproductible, aucune dépendance d'exécution à `librrd` ou à la commande `rrdtool`.

### P11 — Définir les types publics et les erreurs

Proposer une API de haut niveau avant d'en implémenter les algorithmes, par exemple :

- `CreateSpec` : chemin, horodatage de départ, pas de base, sources de données et archives, option de remplacement explicite ;
- `DataSourceSpec` : nom, type, heartbeat, min/max ;
- `ArchiveSpec` : fonction de consolidation, `xff`, nombre de pas consolidés et nombre de lignes ;
- `UpdateValue` : valeur connue (`f64`) ou inconnue (`U`) ;
- `Timestamp` : temps courant ou horodatage explicite ;
- une énumération `Error` stable, avec erreurs de validation et d'E/S séparées.

Ce sont des propositions de design, pas un engagement sur les noms : demander une validation humaine avant de les figer. L'API est 100 % typée (ADR-008) : aucune chaîne au format RRDtool n'est parsée par l'API publique.

**Tests :** tests des valeurs, des erreurs et de la validation des invariants de l'API, sans écriture de fichier.

### P12 — Préparer les données de référence

Établir un petit corpus de cas contrôlés que le `rrdtool` de référence peut traiter : création minimale, plusieurs DS, `U`, mesures numériques, horodatages limites et archives.

Les résultats de référence doivent être stockés dans des fixtures textuelles/manifestes quand c'est possible : sorties de `rrdtool info`, `rrdtool dump`, métadonnées et résultats de fetch, ainsi que version de l'outil et paramètres employés. Les fichiers binaires ne doivent pas devenir des golden files fragiles sans raison.

**Acceptation :** une autre personne peut régénérer le corpus avec les instructions documentées.

## Jalon 2 — définition et validation des paramètres

### P20 — Valider les spécifications DS

Implémenter uniquement les règles de validation DS requises par le périmètre : noms, unicité, type autorisé, heartbeat et bornes min/max. Les contraintes exactes doivent être dérivées de la documentation amont et des profils de fichiers de l'inventaire P00, pas inventées.

**Tests :** cas valides, champs vides, doublons, limites, ordre des bornes, valeur inconnue et erreur structurée attendue.

### P21 — Valider les spécifications RRA

Implémenter uniquement la validation des archives : fonction, `xff`, `steps`, `rows`, compatibilité avec le pas de base, calcul de tailles et débordements arithmétiques.

**Tests :** valeurs minimales/maximales, valeurs nulles interdites, overflow, archives répétées et mélanges valides/invalides.

### P22 — Prévoir l'extension des types DS (COUNTER, ABSOLUTE, COMPUTE)

**But :** poser les jalons pour supporter les types DS documentés mais absents des profils embarqués, sans les implémenter en V1.

Travail limité à :

- lister les types DS restants (COUNTER, ABSOLUTE, COMPUTE, DCOUNTER, DDERIVE) avec leur sémantique PDP documentée ;
- définir le contrat d'extension : chaque nouveau type doit arriver avec ses tests de sémantique et sa comparaison différentielle avec l'oracle ;
- réserver la place dans l'API (enum DS type) pour les accepter plus tard sans casser la compatibilité ;
- rejeter explicitement ces types en V1 avec une erreur structurée dédiée.

**Acceptation :** l'énumération des types est extensible sans rupture, et le rejet de COUNTER/ABSOLUTE/COMPUTE en V1 est testé.

## Jalon 3 — format et opération `create`

### P30 — Modéliser le format RRD en types Rust privés

Implémenter les structures de représentation du format et les conversions numériques/endianess exigées par la version visée. Chaque structure doit être reliée à une référence documentaire ou à un test de référence. Éviter de recopier le code source de l'implémentation amont ; coder à partir du contrat documenté et des observations.

**Tests :** tailles, encodage/décodage aller-retour, valeurs limites et octets attendus pour des structures minimales.

### P31 — Écrire un fichier minimal

Écrire l'en-tête et les structures minimales nécessaires au fichier retenu. Aucun calcul de mise à jour n'est ajouté à cette étape.

**Tests :** comparaison des métadonnées avec l'oracle, fichier tronqué, erreurs d'écriture et contrôle des tailles calculées.

### P32 — Implémenter `create` pour un cas minimal

Prendre un `CreateSpec` déjà validé et créer le plus petit fichier qui comprend une seule DS et une seule RRA prise en charge.

**Tests :** création réussie, inspection externe, chemin absent/inaccessible, fichier existant (erreur `FileExists` et option de remplacement explicite), création partielle interrompue et absence de fuite de fichier temporaire.

### P33 — Étendre `create` aux profils du périmètre

Étendre le cas minimal aux définitions rencontrées dans les profils de fichiers de l'inventaire P00. Dans ces profils, les RRA sont construites autour de `AVERAGE` et de différents multiplicateurs de pas et nombres de lignes ; ces valeurs doivent venir de l'inventaire P00, pas être codées en dur sans justification.

**Tests :** une fixture par famille de profil retenue et comparaison des métadonnées avec la référence.

### P34 — Sécuriser la création

Ajouter la gestion des limites de taille, les vérifications des conversions, la politique de remplacement explicite (ADR-005), la stratégie de fichier temporaire/renommage si nécessaire et les erreurs d'E/S reproductibles.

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

Connecter validation temporelle, PDP, RRA et écriture du fichier pour le contrat défini par P00/P01.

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

### P51 — Vérifier avec le lecteur `javascriptrrd`

Ouvrir les fichiers produits par le crate avec la version cible de `javascriptrrd` (celle embarquée dans RPi-Monitor 2.13) et exécuter un parcours de lecture complet : métadonnées, DS, RRA, `last_up`, données consolidées.

**Acceptation :** le lecteur cible lit les fichiers du périmètre retenu sans aucun changement, ou tout changement requis est soumis à une décision séparée.

## Jalon 6 — durcissement

### P60 — Tests de propriétés et génératifs

Ajouter des tests basés sur des propriétés : encodage/décodage cohérent, pointeurs toujours dans les bornes, nombre de lignes conservé, dates ordonnées après une mise à jour valide et invariants de structure. Les propriétés doivent rester spécifiques au modèle RRD, et pas simplement tester que le code ne panique pas.

### P61 — Fuzzing des entrées et fichiers

Fuzzer les structures de fichiers et les chemins d'erreur avec des limites de temps/mémoire. Stocker les cas minimaux qui trouvent un bug comme tests de régression.

### P62 — Vérification de la portabilité et des ressources

Tester sur Linux x86_64 et l'architecture ARM64/ARMv7 réellement visée, les permissions, les chemins, les tailles importantes et les accès concurrents selon les garanties retenues.

### P63 — Performance minimale

Mesurer la création et la mise à jour dans un scénario représentatif. Ne faire aucune optimisation avant d'avoir des mesures reproductibles et des tests qui protègent la sémantique.

## Jalon 7 — livraison du crate

### P70 — Finaliser documentation et API

Documenter l'API publique, les erreurs, les versions de format supportées, les types DS/RRA inclus, les limites, des exemples Rust et la procédure de reproduction des tests. Ajouter des exemples qui ne dépendent pas d'un environnement spécial.

### P71 — CI et règles de protection

La CI doit exécuter au minimum : formatage, lint, tests normaux, tests différentiels disponibles, couverture, campagne de mutants, et tests ciblés sur les plateformes prises en charge. Les seuils ne doivent pas pouvoir être abaissés silencieusement.

### P72 — Revue finale avec humain

Présenter : résumé du comportement supporté, rapport de compatibilité (`rrdtool` oracle + `javascriptrrd`), rapports de couverture et mutations, limites connues, changements d'API, risques restants et procédure de retour arrière.

### P80 — Build et paquet reproductibles

Construire le crate pour chaque architecture cible de façon reproductible (`Cargo.lock`, `rust-toolchain.toml`) et documenter la procédure de lecture des fichiers produits par `javascriptrrd`.

**Tests :** build reproductible sur une machine propre, vérification qu'aucun compilateur ni `rrdtool`/`librrd` n'est requis au runtime, et lecture d'un fichier produit par le lecteur cible.  
**Acceptation humaine :** les artefacts sont produits aux bons emplacements et la compatibilité lecteur est démontrée.

## Structure du dépôt

La seule référence est `AGENTS.md` §1. Ne créer un sous-répertoire que lorsque les modules le justifient, et ne pas générer à l'avance des modules vides.

## Convention de commit

Privilégier un commit par sous-étape acceptée, par exemple :

- `docs: characterize javascriptrrd reader contract (P00)`
- `test: characterize unknown updates (P43)`
- `feat: validate data-source specification (P20)`
- `docs: close P02 in current-task (P02)` — commit de clôture : un seul fichier (`prompt-context/current-task.md`), déclenché par `VALIDÉ P02`

Un commit ne doit pas mêler plusieurs étapes non liées. Toute exception est expliquée dans le résumé de livraison.
