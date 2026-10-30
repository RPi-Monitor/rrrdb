# Contrat de compatibilité initial

Ce document délimite ce que le crate doit imiter et ce qui doit encore être confirmé. Il ne prétend pas couvrir l'ensemble des possibilités de RRDtool.

## 1. API directe identifiée

Le code serveur de RPi-Monitor utilise directement les appels Perl suivants du module `RRDs` :

| Fonction | Rôle dans le périmètre |
|---|---|
| `RRDs::create(...)` | Créer un fichier RRD configuré avec un pas de base, des DS et des archives RRA. |
| `RRDs::update(...)` | Ajouter les nouvelles valeurs à la base RRD. RPi-Monitor envoie `N:<valeur>` pour une valeur numérique et `N:U` lorsqu'une valeur n'est pas exploitable comme valeur numérique, dans le chemin observé. |

Les autres commandes RRDtool telles que `graph`, `fetch`, `info`, `last` ou `tune` ne doivent pas être incluses au périmètre initial comme API Rust indépendantes, sauf si l'inventaire du code/configuration de la version choisie révèle un appel qui l'exige.

Le lecteur JavaScript `javascriptrrd` doit être considéré comme un consommateur aval. Si la compatibilité avec RPi-Monitor est exigée, le fichier généré doit lui rester lisible.

## 2. Sémantique générale de `create`

La documentation RRDtool indique que `create` prépare un fichier RRD initialisé à la taille finale prévue, avec des données initialement inconnues. Le pas (`step`) définit l'intervalle de base ; chaque définition DS décrit une source de données ; les RRA définissent les archives consolidées conservées.

Le contrat Rust de première version doit prendre en compte les catégories d'arguments suivantes :

- chemin du fichier ;
- heure de départ ;
- pas de base ;
- DS avec nom, type, heartbeat et min/max ;
- RRA avec fonction de consolidation, facteur `xff`, nombre de pas par point consolidé et nombre de lignes.

### Paramètres observés dans le chemin étudié

Le code étudié construit les définitions DS dynamiquement et construit des RRA `AVERAGE` avec différents multiplicateurs du pas et nombres de lignes. Les valeurs doivent être reprises de la révision précise du code et de sa configuration. Le crate ne doit pas figer arbitrairement un unique tableau RRA pour toutes les installations.

Exemples de formes de définitions rencontrées dans ce chemin :

```text
DS:<nom>:<type>:600:<min>:<max>
RRA:AVERAGE:0.5:<steps>:<rows>
```

Les exemples sont des formes de paramètres, pas des valeurs universelles. Le `heartbeat`, `min`, `max`, `steps` et `rows` effectifs doivent provenir de l'inventaire P00.

## 3. Sémantique générale de `update`

La documentation amont décrit `update` comme une opération qui aligne/interpole les valeurs entrantes dans la base selon le pas et les propriétés des DS. `U` signifie que la valeur d'une source est inconnue ; ce n'est pas zéro.

Le contrat Rust doit traiter, au moins pour le périmètre retenu :

- une mise à jour avec le temps courant, lorsqu'elle est exprimée avec `N` dans le chemin compatible ;
- le nombre et l'ordre des valeurs par rapport aux DS ;
- les valeurs numériques et inconnues ;
- les valeurs en dehors des contraintes min/max ;
- le heartbeat et les intervalles sans données ;
- les temps égaux ou antérieurs au dernier update ;
- les calculs PDP et les points consolidés écrits dans chaque RRA ;
- la progression et le rebouclage des pointeurs des archives ;
- le comportement documenté en cas de fichier invalide ou d'échec d'E/S.

## 4. Types DS : stratégie de portée

Ne pas promettre tous les types DS de RRDtool dès la première version. P00 doit établir les types réellement émis dans les configurations RPi-Monitor supportées.

Ordre conseillé :

1. commencer avec les types obligatoires dans le corpus réel, en documentant chaque formule ;
2. ajouter un type DS uniquement avec ses tests de sémantique et sa comparaison avec l'oracle ;
3. rejeter explicitement les types non pris en charge au lieu de les traiter comme `GAUGE` ;
4. ajouter ultérieurement d'autres types si la demande existe et si leurs exigences de compatibilité sont couvertes.

Les types `GAUGE`, `COUNTER`, `DERIVE` et `ABSOLUTE` ne sont pas interchangeables. Les types supplémentaires comme `DCOUNTER`, `DDERIVE` ou `COMPUTE` ne doivent être acceptés que si l'inventaire les exige et que leur sémantique est implémentée et testée.

## 5. Compatibilité de fichier

C'est une décision de conception critique. Deux options existent :

### Option A — fichier RRD compatible (recommandée)

Le crate écrit le format binaire RRD adéquat et les consommateurs existants peuvent inspecter les fichiers sans patch privé.

Critères :

- inspection par `rrdtool info` ou équivalent de la version de référence ;
- résultats de lecture/inspection cohérents avec le comportement attendu ;
- lecture avec la version cible de `javascriptrrd` ;
- layout binaire de chaque architecture cible (taille de `long`, alignement, endianness) : le format RRD reprend la disposition mémoire C native ;
- compatibilité vérifiée sur les fixtures et versions annoncées.

### Option B — format privé

Le crate utilise son propre stockage. Cette option réduit potentiellement le coût du format mais ne permet pas d'affirmer que le fichier est compatible RRDtool. Elle ne remplace pas directement la base RRD consommée par RPi-Monitor sans un adaptateur ou une évolution du lecteur.

**Règle :** choisir A ou B explicitement au jalon P01. Ne pas les confondre dans l'API, la documentation ou les promesses de livraison.

## 6. Comparaison avec l'implémentation de référence

RRDtool doit être utilisé comme oracle comportemental dans les tests, non comme une dépendance du binaire livré.

Pour un jeu d'entrées identique :

1. créer la base de référence et celle du crate dans des répertoires temporaires séparés ;
2. appliquer la même séquence d'updates ;
3. examiner les métadonnées et les résultats de données récupérables ;
4. comparer les valeurs et horodatages avec une tolérance seulement quand la documentation ou la représentation flottante la justifie ;
5. conserver les différences acceptées avec une raison, une version d'outil et un cas de test ;
6. ne jamais considérer une différence comme acceptable uniquement parce qu'elle rend le test plus facile.

Pour les scénarios utilisant `N`, fixer ou injecter l'horloge si cela est possible, ou contrôler les différences de temps par une méthode documentée. Un test ne doit pas dépendre d'une course avec l'horloge système.

## 7. Hors périmètre de la V1 (sauf découverte contraire à P00)

- génération de graphes PNG/SVG par `RRDs::graph` ;
- API publique d'exportation (`xport`) ;
- outils de maintenance (`tune`, `resize`, `restore`, `dump`) ;
- tous les formats historiques ou toutes les versions historiques de fichiers RRD ;
- toutes les fonctions de consolidation et types DS possibles sans justification par la configuration ;
- service daemon ou intégration `rrdcached` ;
- promesse de compatibilité avec toute version présente et future de RRDtool.

Le lecteur JavaScript peut rester responsable de la visualisation tant que son accès aux fichiers produits est préservé et validé.

## 8. Références techniques

- [RRDtool — rrdcreate](https://oss.oetiker.ch/rrdtool/doc/rrdcreate.en.html)
- [RRDtool — rrdupdate](https://oss.oetiker.ch/rrdtool/doc/rrdupdate.en.html)
- [Source amont de la création RRD](https://github.com/oetiker/rrdtool/blob/master/src/rrd_create.c)
- [RPi-Monitor — rpimonitord](https://github.com/RPi-Monitor/RPi-Monitor/blob/main/src/usr/bin/rpimonitord)
- [RPi-Monitor — lecteur JavaScript RRD](https://github.com/RPi-Monitor/RPi-Monitor/tree/main/src/usr/share/rpimonitor/web/js/javascriptrrd)
