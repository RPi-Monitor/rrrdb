# P118 — Réduire la duplication des helpers de tests

**État initial :** à préparer.

## Objectif

Des helpers et générateurs aléatoires sont recopiés; certains tests nettoient leurs répertoires seulement sur succès.

## Plan de travail

Repérer les helpers réellement communs; réutiliser `tests/integration/common.rs` et `atomic::testkit` lorsque cela simplifie; introduire le nettoyage RAII là où il évite les fuites.

## Acceptation

La duplication ciblée baisse sans nouvelle abstraction inutile; les tests nettoient leurs ressources même en cas d’échec. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
