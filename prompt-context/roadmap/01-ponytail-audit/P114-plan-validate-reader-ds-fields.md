# P114 — Valider les champs DS lus depuis le fichier

**État initial :** à préparer.

## Objectif

Le lecteur semble appliquer des règles plus permissives que le writer aux noms DS et à `last_up_usec`.

## Plan de travail

Comparer les invariants de validation à la création; rejeter les valeurs mal formées comme fichier corrompu; ajouter des tests de fichiers fabriqués.

## Acceptation

Le reader refuse les valeurs hors contrat avec une erreur structurée, sans accepter d’état public incohérent. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
