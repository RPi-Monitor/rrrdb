# Vue d'ensemble — crate Rust natif compatible avec RRDTool pour RPi-Monitor

**Langue :** français  
**Approche :** incrémentale, test-first, avec double validation humaine à chaque étape (`DÉMARRE Pxx` avant le travail, `VALIDÉ Pxx` après les tests) et accord préalable pour chaque commit

## Objectif

Créer un crate Rust autonome qui réimplémente en Rust les opérations RRD dont RPi-Monitor a directement besoin, sans appeler `librrd` via FFI et sans lancer le binaire `rrdtool` à l'exécution.

L'analyse du code de RPi-Monitor a identifié deux appels Perl directs :

- `RRDs::create(...)` : création d'une base RRD, de ses sources de données (*data sources*, DS) et de ses archives (*round-robin archives*, RRA).
- `RRDs::update(...)` : ajout des mesures et transmission de `U` quand une valeur n'est pas exploitable comme valeur numérique.

Le lecteur/afficheur JavaScript de RPi-Monitor repose également sur `javascriptrrd`. Par conséquent, **si le crate doit remplacer le stockage actuel, la compatibilité du fichier `.rrd` avec les consommateurs existants est une exigence centrale**, et non un détail d'implémentation.

## Hypothèses de départ à confirmer au jalon 0

Le plan part des hypothèses suivantes afin de pouvoir avancer sans bloquer sur une question préalable.

1. **Rust natif** signifie : algorithmes et accès fichier implémentés en Rust, sans lien FFI avec `librrd` et sans exécution de `rrdtool` en production.
2. Les fichiers produits doivent être compatibles avec RRDtool, en particulier lisibles par les versions cibles de `rrdtool` et le lecteur RRD de RPi-Monitor.
3. Le premier périmètre est le sous-ensemble réellement utilisé par RPi-Monitor (`create` et `update`, DS/RRA rencontrés dans sa configuration), pas une réimplémentation immédiate de toutes les commandes RRDtool.
4. Le binaire `rrdtool` pourra être utilisé **dans les tests de développement seulement** comme oracle de compatibilité, sans devenir une dépendance d'exécution du crate.
5. Chaque étape sera proposée et livrée séparément. Aucune étape suivante ne doit commencer sans validation explicite de l'utilisateur.

Si la compatibilité binaire native ne peut pas être démontrée lors du prototype, le projet doit s'arrêter à un jalon de décision : soit résoudre le format, soit choisir explicitement un format privé en acceptant qu'il ne remplace pas un fichier RRD standard. Il ne faut pas continuer en prétendant que les deux formats sont compatibles.

## Documents du dossier

- [`PLAN.md`](PLAN.md) — seul plan : étapes ordonnées (crate, puis intégration Perl et installation) et critères d'acceptation.
- [`STRATEGIE_TESTS.md`](STRATEGIE_TESTS.md) — définition opérationnelle des objectifs de couverture de code et de mutation à 100 %.
- [`CONTRAT_COMPATIBILITE.md`](CONTRAT_COMPATIBILITE.md) — périmètre fonctionnel initial, comportement à caractériser et protocole de comparaison.
- [`INTEGRATION_PERL.md`](INTEGRATION_PERL.md) — conception du remplacement de `RRDs` par le crate dans RPi-Monitor (FFI, module Perl, build, `install.sh`).
- [`RULES.md`](RULES.md) — règles de codage et contrôles de validation.
- [`current-task.md`](current-task.md) — étape active et état d'avancement.
- [`decisions.md`](decisions.md) — registre des décisions validées.

## Références de départ

- Code de RPi-Monitor : [`src/usr/bin/rpimonitord`](https://github.com/RPi-Monitor/RPi-Monitor/blob/main/src/usr/bin/rpimonitord)
- Lecteur JavaScript RRD : [`javascriptrrd`](https://github.com/RPi-Monitor/RPi-Monitor/tree/main/src/usr/share/rpimonitor/web/js/javascriptrrd)
- Documentation officielle de `rrdcreate` : https://oss.oetiker.ch/rrdtool/doc/rrdcreate.en.html
- Documentation officielle de `rrdupdate` : https://oss.oetiker.ch/rrdtool/doc/rrdupdate.en.html
- Implémentation de référence de création (source amont) : https://github.com/oetiker/rrdtool/blob/master/src/rrd_create.c
- Mesure de couverture Rust avec `cargo-llvm-cov` : https://github.com/taiki-e/cargo-llvm-cov
- Mutation testing Rust avec `cargo-mutants` : https://mutants.rs/

## Définition du succès final

Le crate est considéré prêt à être envisagé pour remplacer le chemin RRD de RPi-Monitor uniquement lorsque :

- le contrat `create`/`update` utilisé par RPi-Monitor est écrit et validé ;
- le fichier créé est lisible par les consommateurs visés et les résultats de mise à jour correspondent aux résultats de référence sur le corpus convenu ;
- toutes les validations et erreurs annoncées ont des tests ;
- la couverture mesurée atteint les seuils de [`STRATEGIE_TESTS.md`](STRATEGIE_TESTS.md) ;
- le rapport de mutation n'a aucun mutant survivant non expliqué ;
- l'intégration, la documentation, les limites connues et la procédure de reproduction sont validées par un humain.

La couverture à 100 % augmente la confiance, mais ne constitue pas une preuve mathématique d'absence de défauts ni de compatibilité avec toutes les versions de RRDtool. La version de référence et le périmètre de compatibilité doivent être figés explicitement.
