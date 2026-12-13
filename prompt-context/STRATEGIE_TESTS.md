# Stratégie de tests — objectif 100 % couverture et 100 % mutation

## 1. Ce que les chiffres doivent signifier

« Couverture à 100 % » et « couverture des mutations à 100 % » sont des objectifs stricts, mais ils ne désignent pas la même chose.

- **Couverture de code** : les parties mesurables du code de production sont effectivement exécutées par la suite de tests.
- **Mutation testing** : on modifie automatiquement de petites expressions du code afin de vérifier que les tests détectent les changements de comportement. Un test qui exécute une ligne sans contrôler son résultat peut donner une bonne couverture sans détecter un défaut.

Ces mesures ne prouvent pas l'absence de tous les bugs. Elles constituent des portes de qualité, complétées par les tests différentiels avec RRDtool, les propriétés, le fuzzing et la revue humaine.

## 2. Objectifs de couverture à imposer

Pour le code de production écrit pour le crate :

| Mesure | Seuil exigé | Règle |
|---|---:|---|
| Couverture des lignes | 100 % | Aucune ligne de production manquante sans exception approuvée et documentée. |
| Couverture des régions/instructions instrumentées | 100 % | Tous les blocs/régions mesurables par l'outil doivent être atteints. |
| Couverture des branches | 100 % | Mesurer avec la configuration/toolchain qui permet la couverture de branches ; certaines fonctions de l'outil sont instables et peuvent nécessiter Nightly. |
| Tests de tous les chemins d'erreur définis | 100 % du catalogue d'erreurs | Chaque variante d'erreur publique et chaque branche d'échec prévue a un test. |
| Exclusions | Aucune exclusion tacite | Toute exclusion doit avoir une raison écrite et être approuvée avant de fusionner. |

Outil de départ recommandé : [`cargo-llvm-cov`](https://github.com/taiki-e/cargo-llvm-cov). La documentation précise que la couverture de branches est une fonctionnalité optionnelle/instable et peut demander Nightly : il faut donc figer et vérifier la toolchain au début du projet. Les rapports doivent indiquer la version de Rust, LLVM et `cargo-llvm-cov`.

**Métrique de référence (ADR-013) : couverture combinée multi-largeurs.** Le rapport chiffré de référence est le lcov combiné (max par ligne/branche) des runs x86_64 et 32 bits — proxy i686 en local, armhf via docker en CI (P62) — produit par `./scripts/generate-reports.sh` (`reports/coverage/lcov.info`). Les chemins 32 bits y sont réellement exécutés : le seuil de 100 % est atteint **sans aucune exclusion** (ADR-009, qui excluait ces chemins du seul rapport x86_64, est remplacé). La couverture de branches est mesurée sur nightly avec `--branch`.

Ne pas traiter les tests eux-mêmes, les fixtures, le code généré ou les benchmarks comme code métier à couvrir. Ces catégories peuvent être exclues de la métrique de production selon des règles clairement écrites. Ne pas marquer une fonction comme exclue simplement parce qu'elle est difficile à tester.

## 3. Définition stricte du 100 % en mutation

Outil de départ recommandé : [`cargo-mutants`](https://mutants.rs/).

Définir un **mutant éligible** comme une mutation générée par la version figée de l'outil qui compile et dont le résultat peut être évalué par la suite de tests. Les catégories à déclarer séparément sont :

- **tué (killed)** : les tests échouent comme prévu ;
- **survivant (missed)** : les tests passent malgré la modification ;
- **non viable** : la mutation ne compile pas ;
- **équivalent/indécidable** : la mutation n'a pas d'effet observable sur le contrat testé, ou son effet ne peut pas être distingué raisonnablement.

Portes de qualité :

1. **Score de mutation de 100 % sur les mutants éligibles et non équivalents.** Aucun survivant accepté par défaut.
2. **Zéro mutant survivant non trié.** Tout survivant doit être corrigé par un meilleur test, ou faire l'objet d'une analyse documentée et d'une décision humaine explicite.
3. **Tous les mutants non viables et équivalents sont comptabilisés.** Une exclusion n'est pas un mutant tué : le rapport doit afficher la catégorie séparément.
4. **Aucun `skip` silencieux.** Tout `#[mutants::skip]`, filtre de module ou exclusion liée au moteur de mutation nécessite une justification, une entrée dans `decisions.md` et une approbation. Le but est de couvrir tous les modules de production éligibles, pas seulement d'obtenir un joli ratio.
5. **Mutations ciblées manuelles en plus de l'outil**, notamment pour les règles arithmétiques et temporelles critiques que les mutations automatiques ne représentent pas suffisamment.

Pour éviter une interprétation trompeuse, publier à la fois le score (mutants tués / mutants éligibles non équivalents), le nombre total de mutants éligibles, le nombre non viables, les équivalents approuvés et la liste des survivants. Le pourcentage seul n'est pas suffisant.

## 4. Familles de tests obligatoires

### A. Tests unitaires

Tester chaque règle isolément : validation des specs, parsing, conversions, calculs temporels, calcul PDP, propagation de `U`, calcul de consolidation, pointeurs circulaires, décodage et encodage du format, et erreurs.

Chaque test doit asserter un résultat précis ou une erreur précise. Éviter les tests qui ne font qu'appeler une fonction et vérifier qu'il ne se produit pas de panique.

### B. Tests d'intégration

Tester l'API publique avec de vrais fichiers temporaires : créer une base, rouvrir le fichier, appliquer une séquence de mises à jour, vérifier les métadonnées et les invariants, puis vérifier le comportement en cas de données invalides et d'erreurs d'E/S.

### C. Tests différentiels avec RRDtool

RRDtool est l'oracle externe pour comparer le comportement. Il est permis en environnement de test, mais pas requis par l'API runtime du crate.

Pour chaque scénario, lancer les mêmes entrées sur l'implémentation de référence et sur Rust, puis comparer les observations pertinentes : structure, timestamp, nombre de DS/RRA, valeurs PDP/CDP récupérables et résultats d'inspection. Les sorties qui varient selon la version ou le temps réel doivent être contrôlées/normalisées de façon explicite, jamais ignorées sans explication.

Conserver une version de RRDtool de référence reproductible. Toute montée de version doit relancer et faire revoir le corpus.

### D. Tests de propriétés

Exemples de propriétés utiles :

- un fichier encodé puis relu conserve la structure représentable ;
- aucun index/pointeur de RRA ne sort des limites ;
- une mise à jour valide ne fait pas régresser le dernier horodatage enregistré ;
- chaque RRA conserve son nombre de lignes ;
- un `U` ne doit jamais devenir silencieusement zéro ;
- les tailles et offsets calculés restent cohérents et ne débordent pas.

### E. Tests d'erreurs et d'injection de panne

Injecter les erreurs d'ouverture, lecture, écriture, renommage et synchronisation quand l'architecture le permet. Vérifier la garantie explicite de cohérence du fichier après chaque échec.

### F. Fuzzing

Fuzzer le parseur d'entrées et le lecteur de fichiers. Toute découverte de bug doit produire un cas de régression déterministe.

## 5. Mutation testing orienté domaine

En plus des mutations de `cargo-mutants`, créer une checklist de mutations manuelles pour les points suivants :

- remplacer `>` par `>=` et inversement sur les frontières temporelles ;
- décaler d'une unité `step`, `heartbeat`, `steps` ou `rows` ;
- inverser une vérification min/max ;
- remplacer une valeur inconnue par zéro ;
- changer la condition qui décide si un PDP est connu ;
- utiliser moyenne au lieu de la fonction de consolidation attendue ;
- oublier de faire tourner un pointeur circulaire ;
- inverser une branche de parsing ;
- ignorer une erreur d'E/S ;
- écrire une valeur sans mettre à jour son horodatage, ou l'inverse.

Chaque mutation manuelle doit être appliquée séparément à une copie ou branche de travail, et un test pertinent doit échouer. Conserver les résultats comme artefact de CI ou rapport de release.

## 6. Gates de CI

Au minimum, chaque pull request doit lancer :

1. les contrôles de `RULES.md` §4 ;
2. tests d'intégration et tests différentiels disponibles ;
3. rapport de couverture avec seuil strict et vérification de lignes/régions/branches ;
4. mutations dans le périmètre du changement par étape (`cargo mutants -f <fichiers src/*.rs modifiés>`, ADR-034), puis campagne complète en clôture de phase (`P122`, `./scripts/generate-reports.sh`) et avant release ;
5. vérification que les fichiers de rapports et la liste des exclusions sont produits.

Les noms exacts des commandes et le support des branches doivent être validés avec la toolchain effectivement choisie en P10. Ne pas copier une commande non vérifiée dans un badge de CI en la considérant comme preuve.

## 7. Processus de tri des mutants

Pour chaque mutant survivant :

1. Lire le diff de mutation.
2. Identifier le contrat fonctionnel que la mutation viole (ou démontrer pourquoi elle ne le viole pas).
3. Ajouter un test qui fait échouer l'implémentation mutée, si le mutant est pertinent.
4. Rejouer le test normal puis le mutant.
5. Si la mutation est équivalente, documenter la preuve et la faire approuver par l'humain ; ne pas la reclasser équivalente uniquement pour franchir le seuil.

Le but est d'obtenir zéro mutant pertinent survivant. Un score élevé obtenu au prix d'exclusions non examinées ne respecte pas l'objectif.

## 8. Rapport de validation de chaque étape

Chaque livraison d'étape doit montrer :

- ce qui a changé et pourquoi ;
- le résultat des tests et la commande exacte ;
- le taux de lignes/régions/branches du code concerné et du crate ;
- le nombre de mutants tués, survivants, non viables et équivalents ;
- le résultat de compatibilité si l'étape touche au format ou aux calculs ;
- les limites et la décision humaine attendue.
