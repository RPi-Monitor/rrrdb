# Contexte du projet

## Objectif

Créer un crate Rust autonome qui écrit des fichiers RRD standard, sans appel à `librrd` par FFI ni à `rrdtool` à l’exécution. Les fichiers produits doivent rester lisibles par `javascriptrrd`, lecteur embarqué dans RPi-Monitor 2.13. RRDtool est utilisé uniquement comme oracle de test.

Le développement est incrémental : une étape à la fois, avec accord préalable avant de commencer, accord préalable avant chaque commit et validation humaine après les vérifications.

## Documents de pilotage

- [`roadmap.md`](roadmap.md) — source unique de l’étape en cours et des étapes restantes.
- [`roadmap/`](roadmap/) — plans détaillés, un fichier par étape, regroupés par phase.
- [`RULES.md`](RULES.md) — qualité du code, contrôles et workflow de commit.
- [`STRATEGIE_TESTS.md`](STRATEGIE_TESTS.md) — objectifs de couverture et de mutation.
- [`decisions.md`](decisions.md) — décisions d’architecture validées.

## Documentation du crate

Les guides destinés aux utilisateurs et les informations de compatibilité sont dans [`../docs/`](../docs/). Les rapports générés sont dans `reports/`.
