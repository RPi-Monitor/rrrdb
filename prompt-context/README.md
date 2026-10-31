# Vue d'ensemble — crate Rust natif compatible RRD, lisible par javascriptrrd

**Langue :** français  
**Approche :** incrémentale, test-first, avec double validation humaine à chaque étape (`DÉMARRE Pxx` avant le travail, `VALIDÉ Pxx` après les tests) et accord préalable pour chaque commit

## Objectif

Créer un crate Rust autonome qui écrit des fichiers RRD au format standard, sans appeler `librrd` via FFI et sans lancer le binaire `rrdtool` à l'exécution.

Le consommateur cible des fichiers `.rrd` produits est le lecteur JavaScript **`javascriptrrd`** embarqué dans RPi-Monitor 2.13, qui lit les fichiers servis bruts par le serveur web. Par conséquent, **la compatibilité du fichier `.rrd` avec `javascriptrrd` est une exigence centrale**, et non un détail d'implémentation. Le crate est une bibliothèque pure (ADR-008) : pas de pont Perl, pas de FFI, pas de CLI — l'API publique est 100 % typée.

## Hypothèses de départ à confirmer au jalon 0

Le plan part des hypothèses suivantes afin de pouvoir avancer sans bloquer sur une question préalable.

1. **Rust natif** signifie : algorithmes et accès fichier implémentés en Rust, sans lien FFI avec `librrd` et sans exécution de `rrdtool` en production.
2. Les fichiers produits doivent être au format RRD standard, lisibles par la version cible de `javascriptrrd` et inspectables par `rrdtool`.
3. Le premier périmètre est le sous-ensemble des profils de fichiers servis par RPi-Monitor (DS/RRA des templates embarqués), pas une réimplémentation immédiate de toutes les commandes RRDtool.
4. Le binaire `rrdtool` pourra être utilisé **dans les tests de développement seulement** comme oracle de compatibilité, sans devenir une dépendance d'exécution du crate.
5. Chaque étape sera proposée et livrée séparément. Aucune étape suivante ne doit commencer sans validation explicite de l'utilisateur.

Si la compatibilité binaire native ne peut pas être démontrée lors du prototype, le projet doit s'arrêter à un jalon de décision : soit résoudre le format, soit choisir explicitement un format privé en acceptant qu'il ne soit pas lisible par `javascriptrrd`. Il ne faut pas continuer en prétendant que les deux formats sont compatibles.

## Documents du dossier

- [`PLAN.md`](PLAN.md) — seul plan : étapes ordonnées et critères d'acceptation.
- [`STRATEGIE_TESTS.md`](STRATEGIE_TESTS.md) — définition opérationnelle des objectifs de couverture de code et de mutation à 100 %.
- [`CONTRAT_COMPATIBILITE.md`](CONTRAT_COMPATIBILITE.md) — périmètre fonctionnel initial, comportement à caractériser et protocole de comparaison.
- [`INVENTAIRE_P00.md`](INVENTAIRE_P00.md) — inventaire de référence du lecteur `javascriptrrd` et des profils de fichiers servis.
- [`RULES.md`](RULES.md) — règles de codage et contrôles de validation.
- [`current-task.md`](current-task.md) — étape active et état d'avancement.
- [`decisions.md`](decisions.md) — registre des décisions validées.

## Références de départ

- Lecteur JavaScript RRD (consommateur cible) : [`javascriptrrd`](https://github.com/RPi-Monitor/RPi-Monitor/tree/main/src/usr/share/rpimonitor/web/js/javascriptrrd)
- Documentation officielle de `rrdcreate` : https://oss.oetiker.ch/rrdtool/doc/rrdcreate.en.html
- Documentation officielle de `rrdupdate` : https://oss.oetiker.ch/rrdtool/doc/rrdupdate.en.html
- Implémentation de référence de création (source amont) : https://github.com/oetiker/rrdtool/blob/master/src/rrd_create.c
- Mesure de couverture Rust avec `cargo-llvm-cov` : https://github.com/taiki-e/cargo-llvm-cov
- Mutation testing Rust avec `cargo-mutants` : https://mutants.rs/

## Définition du succès final

Le crate est considéré prêt à être envisagé pour produire les fichiers RRD consommés par `javascriptrrd` uniquement lorsque :

- le contrat `create`/`update` (API typée) est écrit et validé ;
- le fichier créé est lisible par `javascriptrrd` (version cible) et les résultats de mise à jour correspondent aux résultats de référence (`rrdtool` oracle) sur le corpus convenu ;
- toutes les validations et erreurs annoncées ont des tests ;
- la couverture mesurée atteint les seuils de [`STRATEGIE_TESTS.md`](STRATEGIE_TESTS.md) ;
- le rapport de mutation n'a aucun mutant survivant non expliqué ;
- la documentation, les limites connues et la procédure de reproduction sont validées par un humain.

La couverture à 100 % augmente la confiance, mais ne constitue pas une preuve mathématique d'absence de défauts ni de compatibilité avec tous les lecteurs RRD. La version de référence et le périmètre de compatibilité doivent être figés explicitement.
