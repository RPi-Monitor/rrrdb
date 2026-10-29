# Plan d’intégration du crate Rust dans RPi-Monitor

> **Statut : plan uniquement.** Ce document décrit l’architecture cible, la compilation, les fichiers à livrer, l’installation et les modifications Perl envisagées. Il ne crée aucun code et ne modifie pas RPi-Monitor. Le développement ne commencera qu’après validation humaine des choix indiqués ci-dessous.

## 1. Objectif et périmètre

Remplacer l’utilisation par RPi-Monitor des appels Perl `RRDs::create()` et `RRDs::update()` par une implémentation native en Rust, sans lancer le binaire `rrdtool` à chaque opération et sans dépendre de `librrd` à l’exécution.

Le périmètre initial est volontairement limité aux usages repérés dans RPi-Monitor :

- création des fichiers RRD avec les paramètres employés par le projet (`--start`, `--step`, sources de données `DS` et archives `RRA`) ;
- ajout de mesures avec `update`, y compris la représentation d’une mesure inconnue (`U`) ;
- conservation de fichiers `.rrd` compatibles avec les consommateurs existants, notamment le lecteur JavaScript `javascriptrrd` utilisé dans l’interface web.

Cela ne signifie **pas** que le crate implémentera toute l’interface RRDTool. Avant l’implémentation, il faudra refaire une recherche sur la version exacte du dépôt afin d’identifier tous les appels `RRDs::...`, les variantes d’arguments, les vérifications d’erreur et les scripts auxiliaires. Le périmètre final devra être approuvé sur la base de cet inventaire.

Références du code à auditer :

- `rpimonitord` : <https://github.com/RPi-Monitor/RPi-Monitor/blob/main/src/usr/bin/rpimonitord>
- lecteur JavaScript RRD : <https://github.com/RPi-Monitor/RPi-Monitor/tree/main/src/usr/share/rpimonitor/web/js/javascriptrrd>

## 2. Architecture proposée

```text
rpimonitord (Perl)
   │ appels Perl create(...) et update(...)
   ▼
RPiMonitor::RRD::Rust (module Perl .pm)
   │ couche XS : conversion des arguments Perl ↔ C
   ▼
Interface C stable (ABI publique du crate)
   │ appels externes sûrs et limités
   ▼
Crate Rust : validation des paramètres, moteur RRD, lecture/écriture des fichiers
   │
   ▼
Fichiers .rrd existants de RPi-Monitor
   │
   └── lecture par javascriptrrd dans le navigateur
```

### Pourquoi passer par XS et une interface C ?

Perl ne peut pas appeler directement une API Rust native comme s’il s’agissait d’une fonction Perl ordinaire. Le module **XS** est le pont conventionnel entre Perl et du code natif compilé. Le crate expose une interface C avec des types simples ; le code XS convertit les arguments Perl, appelle cette interface puis transforme les erreurs en erreurs Perl compréhensibles.

L’interface C doit être petite et versionnée. Elle ne doit pas exposer directement des objets Rust, des `String`, des `Vec` ou d’autres structures dont la disposition mémoire n’est pas garantie par l’ABI C. Les erreurs et la propriété de la mémoire doivent avoir des règles explicites. Aucun `panic` Rust ne doit traverser la frontière FFI : les erreurs sont converties en codes de retour et en messages.

Documentation de référence : [Rustonomicon — FFI](https://doc.rust-lang.org/nomicon/ffi.html), [Perl `xsubpp`](https://perldoc.perl.org/ExtUtils::xsubpp), [ExtUtils::MakeMaker](https://perldoc.perl.org/ExtUtils::MakeMaker).

## 3. Choix à valider avant le développement

### 3.1 Nom du module Perl

**Choix recommandé :** créer un nouveau module, par exemple `RPiMonitor::RRD::Rust`, plutôt que de remplacer silencieusement le module système `RRDs`.

Avantages :

- le backend utilisé est explicite dans le code et dans les diagnostics ;
- on évite qu’un module local masque involontairement le module `RRDs` fourni par le système ;
- on ne prétend pas reproduire toute l’API RRDTool si seuls `create` et `update` sont pris en charge ;
- une comparaison temporaire avec l’ancienne implémentation reste possible pendant la migration.

Une couche de compatibilité nommée `RRDs` pourrait être étudiée plus tard si l’objectif zéro modification du code Perl devient prioritaire. Ce n’est pas l’option recommandée pour le premier livrable : elle présente un risque de collision de noms et peut laisser croire que les autres fonctions de `RRDs` existent alors que ce n’est pas le cas.

### 3.2 Bibliothèque Rust statique ou partagée

**Hypothèse de travail :** compiler le crate en `staticlib` et l’intégrer à l’extension XS. Le système installé ne devrait alors avoir à charger que l’extension Perl native, sans rechercher séparément une bibliothèque Rust.

Le prototype devra confirmer que cette méthode fonctionne pour les versions de Perl, l’architecture et le système de compilation ciblés. Les options de l’éditeur de liens et les dépendances natives devront être vérifiées, pas supposées.

**Repli possible :** produire une bibliothèque partagée Rust (`cdylib`) et installer à la fois cette bibliothèque et l’extension XS. Dans ce cas, le paquet devra configurer proprement le chemin de recherche dynamique (par exemple `RUNPATH`) et tester le chargement dans l’environnement du service. Il ne faudra pas dépendre d’un `LD_LIBRARY_PATH` ajouté manuellement dans un terminal.

Ce choix doit être tranché par un prototype minimal avant d’écrire le moteur RRD.

## 4. Modifications Perl prévues

Les noms ci-dessous sont des exemples de cible de conception ; ils ne constituent pas encore un patch.

### 4.1 Import du module

Remplacer l’import du backend historique par l’import du nouveau module natif, selon la structure réellement présente dans `rpimonitord`.

Exemple conceptuel :

```perl
# Avant
use RRDs;

# Après, si ce nom est retenu
use RPiMonitor::RRD::Rust ();
```

**Justification :** charger explicitement le nouveau backend au lieu de dépendre implicitement du module RRDTool installé sur la machine.

### 4.2 Appel de création

Remplacer l’appel `RRDs::create(...)` par l’appel équivalent du nouveau module, en conservant dans un premier temps les arguments fournis par RPi-Monitor.

**Justification :** préserver la configuration métier existante (`--start`, `--step`, `DS`, `RRA`) et limiter le changement au point d’accès au moteur. La conversion des arguments et leur validation seront réalisées dans le module de liaison et le crate Rust.

### 4.3 Appel de mise à jour

Remplacer l’appel `RRDs::update(...)` par son équivalent Rust, sans modifier dans la même étape la collecte des statistiques ni le calcul des valeurs.

**Justification :** isoler la substitution du moteur des changements fonctionnels de RPi-Monitor. Le comportement des timestamps, du template éventuel, des valeurs numériques et de `U` devra être documenté et testé avant le remplacement.

### 4.4 Gestion des erreurs

Pendant l’audit initial, rechercher aussi les usages de `RRDs::error()`, les valeurs de retour, les `eval`, les `die` et tout traitement d’erreur associé aux deux appels. Adapter uniquement ce qui est nécessaire pour maintenir un comportement explicite : succès, erreur de paramètres, erreur d’E/S, fichier invalide ou erreur interne.

**Justification :** le module historique et le nouveau module ne doivent pas diverger silencieusement sur la façon de signaler un échec. Les messages exacts n’ont pas forcément besoin d’être identiques, mais les cas d’erreur, l’arrêt ou la poursuite du traitement et les journaux doivent être définis.

### 4.5 Ce qui ne doit pas changer dans la première migration

Ne pas modifier en même temps :

- les collecteurs et la logique qui calcule les mesures ;
- la fréquence de mise à jour ;
- la configuration des sources DS et archives RRA, sauf correction validée séparément ;
- le format ou le chemin des fichiers utilisés par le service ;
- le lecteur web `javascriptrrd`.

Toute modification supplémentaire devra faire l’objet d’une étape distincte, avec ses propres tests et son propre point de validation humaine.

## 5. Structure de fichiers envisagée

Une organisation possible du dépôt dédié :

```text
rrd-rust/
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml          # version de Rust choisie et épinglée
├── src/
│   ├── lib.rs                   # façade publique Rust et frontière FFI
│   ├── api/                     # opérations create/update
│   ├── format/                  # structure et compatibilité du format RRD
│   └── storage/                 # lecture/écriture et gestion des erreurs
├── include/
│   └── rpimonitor_rrd.h         # contrat C publié (généré ou vérifié)
├── perl/
│   ├── Makefile.PL              # construction de l’extension Perl
│   ├── Rust.xs                  # pont XS → API C Rust
│   ├── lib/
│   │   └── RPiMonitor/RRD/Rust.pm
│   └── t/
│       ├── 00-load.t
│       ├── 10-create.t
│       ├── 20-update.t
│       └── 30-errors.t
├── tests/
│   ├── fixtures/                # configurations et fichiers RRD de test
│   └── integration/             # tests de compatibilité
├── scripts/
│   ├── build.sh                 # commandes de build reproductibles
│   └── package.sh               # staging ou construction du paquet
└── README.md
```

Cette arborescence est indicative : les noms et la séparation des modules seront validés avant d’être figés. Il faut conserver `Cargo.lock` pour rendre les builds d’application reproductibles, épingler la version de Rust choisie et documenter les outils nécessaires.

## 6. Compilation : séquence prévue

La chaîne de build se compose de deux éléments natifs distincts : le crate Rust et l’extension chargeable par Perl.

### 6.1 Préparer l’environnement de compilation

Pour compiler depuis les sources, l’environnement doit disposer au minimum de :

- la version de Rust et de Cargo épinglée par le projet ;
- un compilateur C compatible et les outils de build (`make`, linker, etc.) ;
- Perl et ses en-têtes/configurations de développement pour construire une extension XS ;
- `ExtUtils::MakeMaker`, qui prépare le Makefile de l’extension Perl ;
- les bibliothèques système nécessaires à la cible.

Les noms exacts des paquets système devront être définis pour chaque distribution supportée. Les paquets de développement et les compilateurs sont des dépendances **de compilation** ; ils ne devraient pas être imposés sur une installation de production si un paquet précompilé est fourni.

### 6.2 Vérifier la cible

Le build doit être réalisé pour l’architecture de destination et l’environnement Perl qui chargera l’extension. Il ne suffit pas de compiler pour « Linux » : l’architecture CPU, l’ABI (par exemple ARM 32 bits ou AArch64), la libc et la configuration d’installation de Perl doivent correspondre.

Lors du build, enregistrer notamment :

- la version du compilateur Rust et la version de Cargo ;
- l’architecture et la cible Rust utilisées ;
- les informations d’architecture de Perl (`perl -V`) ;
- la version du compilateur C et les options de lien.

Pour les premières validations, compiler nativement sur une machine cible de test est le chemin le plus simple. La compilation croisée peut être introduite ensuite, une fois les artefacts et les dépendances de liaison confirmés.

### 6.3 Compiler le crate

Une fois le type de liaison validé, configurer `Cargo.toml` pour produire la bibliothèque destinée à la liaison C. Avec l’hypothèse statique, le livrable intermédiaire attendu est typiquement :

```text
target/<cible>/release/librpimonitor_rrd.a
```

La bibliothèque Rust devra être compilée en mode release avec le verrouillage des dépendances, par exemple à l’aide de `cargo build --release --locked --lib --target <cible>`. L’argument `--target` sera omis uniquement pour un build natif lorsque cela est approprié.

Le crate doit fournir une interface C déclarée dans `include/rpimonitor_rrd.h`. Ce fichier doit correspondre exactement aux symboles exportés et aux types FFI. Si un générateur d’en-tête est utilisé, la génération et la vérification de l’en-tête feront partie des contrôles CI.

Commandes indicatives de contrôle Rust, à ajuster à la configuration réelle du workspace :

```sh
cargo test --locked
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release --locked --lib --target <cible>
```

Ces commandes ne construisent pas à elles seules l’extension Perl : elles valident et produisent l’artefact Rust intermédiaire.

### 6.4 Compiler l’extension XS

Dans le répertoire `perl/`, `Makefile.PL` doit :

1. trouver la bibliothèque Rust produite à l’étape précédente ;
2. configurer la compilation XS avec les outils et l’ABI Perl locaux ;
3. inclure les chemins d’en-tête nécessaires ;
4. lier le code XS à la bibliothèque Rust et aux éventuelles bibliothèques système requises ;
5. produire une extension native que Perl puisse charger.

La séquence conceptuelle sera :

```sh
cd perl
perl Makefile.PL
make
make test
```

Le nom et l’emplacement exacts du fichier compilé seront déterminés par la configuration Perl/MakeMaker ; ils ne doivent pas être codés en dur dans `install.sh`. L’extension est généralement installée dans l’emplacement propre à l’architecture de Perl, avec un module `.pm` dans son arbre de modules.

Le build doit échouer clairement si la bibliothèque Rust manque, si les versions/architectures sont incohérentes, ou si la liaison ne peut pas être réalisée. Il ne doit pas télécharger silencieusement des composants non verrouillés pendant l’installation.

### 6.5 Vérifier l’artefact final

Avant tout déploiement, il faut confirmer que :

- Perl peut charger le module en tant que l’utilisateur qui exécutera le service ;
- l’extension native correspond à l’architecture attendue ;
- les symboles et dépendances dynamiques sont résolus ;
- en mode statique, aucune bibliothèque Rust séparée n’est nécessaire à l’exécution ;
- aucune invocation du binaire `rrdtool` ni dépendance runtime à `librrd` ne subsiste dans le chemin visé ;
- `create` puis `update` fonctionnent sur un fichier temporaire et renvoient une erreur contrôlée sur une entrée invalide.

L’absence de dépendance à `rrdtool` devra être vérifiée par inspection des dépendances natives et par un test d’intégration dans un environnement où le binaire ou la bibliothèque historique n’est pas disponible. Il ne suffira pas de constater que le programme compile.

## 7. Fichiers à livrer

Il faut séparer les **sources**, les **artefacts de build** et les **fichiers runtime**.

### 7.1 Dans le dépôt source

| Fichier ou groupe | Rôle |
|---|---|
| `Cargo.toml` et `Cargo.lock` | Définition du crate et versions verrouillées des dépendances Rust. |
| `rust-toolchain.toml` | Version de Rust retenue pour les builds reproductibles. |
| Sources `src/**/*.rs` | Moteur RRD, validation, I/O et interface FFI. |
| `include/rpimonitor_rrd.h` | Contrat entre Rust et le pont C/XS. |
| `perl/Rust.xs` | Adaptateur entre les arguments Perl et les fonctions C. |
| `perl/lib/RPiMonitor/RRD/Rust.pm` | Module Perl chargeable, façade visible par `rpimonitord`. |
| `perl/Makefile.PL` | Construction de l’extension pour la configuration Perl présente. |
| Tests Rust, tests Perl et fixtures | Preuves de comportement, d’erreur et de compatibilité. |
| Scripts de build/packaging | Étapes reproductibles de compilation et de création d’un paquet. |
| Documentation | Dépendances, compilation, installation, diagnostic, ABI et version. |

### 7.2 Artefacts intermédiaires de build

Avec le lien statique retenu, la sortie Rust `librpimonitor_rrd.a` est un artefact intermédiaire servant à lier l’extension XS. Elle est nécessaire au build, mais pas nécessairement à l’exécution si son contenu est intégré à l’extension.

Les fichiers intermédiaires C générés par `xsubpp`, les objets et le répertoire `target/` ne sont pas des livrables runtime. Ils ne doivent pas être copiés en bloc sur les systèmes des utilisateurs.

### 7.3 Dans le paquet runtime

Le paquet destiné à l’installation devrait au minimum contenir :

- `RPiMonitor/RRD/Rust.pm`, installé dans l’arbre de modules Perl approprié ;
- l’extension Perl native compilée pour l’architecture et la version/configuration Perl supportées ;
- les métadonnées de version et, si utile, un fichier de licence ou de notices.

Dans l’hypothèse statique, `librpimonitor_rrd.a`, les sources Rust, Cargo, le compilateur et les en-têtes de développement ne sont pas requis pour exécuter RPi-Monitor.

Si le choix final est une `cdylib`, le paquet devra aussi contenir la bibliothèque Rust partagée et configurer son chemin de chargement de façon déterministe. Ce cas devra être documenté séparément, car il ajoute un fichier runtime et une dépendance de chargement.

**Recommandation de livraison :** construire et tester des paquets pour chaque architecture supportée, puis les installer. Ne pas imposer la compilation de Rust sur chaque appareil en production par défaut. Garder un mode de compilation depuis les sources pour les contributeurs et les plateformes qui ne disposent pas d’un paquet précompilé.

## 8. Plan futur de modification de `install.sh`

`install.sh` n’est pas modifié dans le cadre de ce document. Sa modification fera l’objet d’une étape dédiée après validation du prototype de liaison et du format de paquet.

### 8.1 Comportement attendu

À terme, le script devra :

1. **Détecter la plateforme** : architecture CPU, distribution supportée, version/architecture de Perl et mode d’installation.
2. **Installer le module correspondant** : préférer le paquet précompilé qui correspond à la cible ; éventuellement permettre une compilation depuis les sources explicitement demandée.
3. **Installer aux emplacements corrects** : laisser MakeMaker/le mécanisme de paquet gérer l’arborescence Perl spécifique à la plateforme, au lieu de copier le `.so` dans un répertoire codé en dur.
4. **Vérifier le chargement** : exécuter un test Perl minimal qui charge `RPiMonitor::RRD::Rust` et confirme que l’ABI attendue est disponible.
5. **Vérifier les droits et les dépendances** : s’assurer que le service peut charger l’extension et écrire dans les répertoires RRD existants, sans assouplir inutilement les permissions.
6. **Activer le backend à une étape explicite** : ne changer le backend de `rpimonitord` qu’après la réussite des contrôles.
7. **Échouer proprement** : afficher un diagnostic actionnable, ne pas redémarrer le service avec une installation incomplète et conserver une voie de retour vers le backend précédent pendant la période de migration.

### 8.2 Compilation pendant l’installation ou paquet précompilé ?

Le mode normal recommandé pour un utilisateur est l’installation d’un paquet précompilé et validé. La compilation pendant `install.sh` devrait être réservée au mode développement ou à une plateforme sans paquet disponible, car elle exige un toolchain Rust, les outils XS et les en-têtes de développement de Perl. Elle augmente aussi la durée, les causes possibles d’échec et le nombre de composants nécessaires sur le système cible.

Quel que soit le mode retenu, les builds doivent être faits pour la cible exacte. Il faut éviter de réutiliser une extension compilée pour une autre architecture ou un autre environnement Perl.

### 8.3 Précontrôles et migration réversible

Au premier déploiement, conserver le backend historique disponible jusqu’à ce que les tests d’intégration aient été exécutés. La migration doit permettre de revenir à la version précédente de `rpimonitord` et du module Perl si le chargement, la création des fichiers ou la lecture web échoue.

Le script ne doit pas supprimer `rrdtool` ou ses bibliothèques dans cette étape. Leur retrait éventuel sera un chantier séparé, après vérification qu’aucun autre script, outil de diagnostic ou composant de l’installation n’en dépend encore.

## 9. Étapes avec validation humaine obligatoire

Aucune étape ne commence tant que l’utilisateur n’a pas validé les résultats de la précédente.

| Étape | Livrable à examiner | Critère de validation humaine |
|---|---|---|
| 0. Audit du dépôt | Inventaire de tous les appels `RRDs::...`, de leurs arguments et de leur traitement d’erreur. | Le périmètre exact est approuvé ; aucune fonction appelée n’est oubliée. |
| 1. Contrat FFI | Proposition d’API C, codes d’erreur, propriété mémoire et version d’ABI. | Le contrat est simple, suffisant pour `create`/`update` et stable. |
| 2. Prototype de liaison | Crate minimal compilé puis appelé depuis un programme C et depuis Perl/XS. | Le module peut être chargé sur la cible réelle ; la stratégie statique/partagée est choisie sur des preuves. |
| 3. Contrat de compatibilité RRD | Exemples de commandes, fichiers témoins et attentes de lecture. | La méthode de comparaison avec les outils/consommateurs existants est approuvée. |
| 4. Validation des arguments | Tests dédiés aux options et valeurs que RPi-Monitor transmet. | Les cas acceptés et rejetés sont clairs ; aucune entrée invalide n’est acceptée silencieusement. |
| 5. Création native | Implémentation de `create` et tests unitaires/intégration correspondants. | Les fichiers sont créés avec la structure attendue et peuvent être lus par le consommateur existant. |
| 6. Mise à jour native | Implémentation de `update`, valeurs normales, temporelles et `U`. | Les résultats correspondent au contrat accepté, y compris les erreurs. |
| 7. Pont Perl terminé | Module `.pm`, XS et tests Perl. | Les mêmes scénarios d’utilisation sont accessibles depuis Perl ; la gestion d’erreur est validée. |
| 8. Installation reproductible | Build de paquet pour une architecture cible et tests sur une machine propre. | Les fichiers vont aux bons emplacements ; aucun compilateur n’est requis au runtime en mode paquet. |
| 9. Adaptation de `install.sh` | Patch limité à l’installation, la détection et les précontrôles. | L’installation réussit sur une cible propre et échoue sans casser le service si un prérequis manque. |
| 10. Migration pilote | Rapport de tests RPi-Monitor réel et procédure de retour arrière. | Les fichiers sont lus par l’interface web et le comportement est accepté avant de généraliser. |

À chaque étape, présenter avant de continuer : le changement réalisé, les fichiers touchés, les commandes lancées, les résultats de tests, les limitations connues et les décisions demandées à l’utilisateur.

## 10. Tests à prévoir pour l’intégration

Cette partie complète la stratégie de couverture du crate ; elle se concentre sur les frontières entre les composants.

### Rust et FFI

- tests unitaires des règles internes ;
- tests d’intégration de `create` et `update` avec les paramètres réellement produits par RPi-Monitor ;
- gestion des pointeurs nuls, chaînes invalides, arguments absents ou incohérents et tailles limites ;
- erreurs d’accès disque et fichiers incomplets ;
- vérification qu’aucune panique ne franchit la frontière FFI ;
- tests des codes de retour et messages d’erreur.

### Perl/XS

- chargement du module depuis le chemin d’installation prévu ;
- passage d’arguments et conversion des valeurs ;
- création suivie d’une mise à jour ;
- propagation des erreurs à Perl ;
- exécution sous le même utilisateur et dans l’environnement du service, pas uniquement depuis un shell développeur.

### Compatibilité de bout en bout

- créer un fichier RRD de test avec le backend de référence et avec le backend Rust ;
- injecter les mêmes séries de mises à jour dans des fichiers séparés ;
- comparer les informations et valeurs observables pertinentes ;
- vérifier la lecture des fichiers par `javascriptrrd` ;
- tester une absence de `rrdtool` dans l’environnement de validation du nouveau backend ;
- contrôler les droits, la persistance après redémarrage et les chemins réels de RPi-Monitor.

L’égalité binaire des fichiers ne doit pas être exigée par défaut sans preuve que le format impose une représentation strictement identique. Les critères doivent comparer les propriétés observables et les résultats de données attendus ; les différences de représentation internes devront être documentées. La compatibilité du format reste toutefois bloquante si les lecteurs existants ne peuvent pas ouvrir le fichier ou interprètent les données différemment.

## 11. Critères de livraison

La migration n’est prête que lorsque tous les points suivants sont satisfaits :

- le périmètre des fonctions utilisées par RPi-Monitor a été réaudité sur le commit ciblé ;
- l’extension XS se compile de façon reproductible pour chaque architecture annoncée comme supportée ;
- les tests Rust, FFI, Perl et de bout en bout passent ;
- les objectifs de 100 % de couverture de code et de score de mutation définis dans la stratégie de tests du projet sont satisfaits pour le périmètre mesurable, avec les exclusions éventuelles justifiées et examinées ;
- les fichiers RRD restent utilisables par les consommateurs actuels ;
- la voie de fonctionnement testée ne dépend ni de l’exécutable `rrdtool`, ni de `librrd` au runtime ;
- les fichiers runtime et leurs emplacements sont documentés ;
- `install.sh` détecte les incompatibilités et s’arrête avec un diagnostic exploitable ;
- la procédure de retour arrière a été exécutée avec succès lors d’un test pilote.

## 12. Résumé des changements attendus

Le changement applicatif Perl devrait rester réduit : chargement de `RPiMonitor::RRD::Rust`, renommage des appels `create` et `update`, et ajustement ciblé de la gestion d’erreur après l’audit. Le cœur des règles de stockage et du format est implémenté en Rust. Le pont XS se limite à convertir les arguments et à traduire les résultats.

La modification de `install.sh` viendra plus tard, quand le format du paquet, le chemin d’installation Perl et le mode de liaison auront été validés sur une vraie cible. Le plan privilégie des paquets précompilés pour les installations de production et conserve la compilation depuis les sources comme option de développement.

Aucun changement n’est à appliquer maintenant : le premier jalon est l’audit du dépôt et la validation de cette architecture.
