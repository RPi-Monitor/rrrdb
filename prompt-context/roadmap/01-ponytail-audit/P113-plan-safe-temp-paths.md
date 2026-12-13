# P113 — Rendre les chemins temporaires robustes

**État initial :** à préparer.

## Objectif

Le nom temporaire dépend du nom UTF-8 et le nettoyage peut supprimer un fichier préexistant que l’appel n’a pas créé.

## Plan de travail

Examiner une génération de nom courte compatible avec `OsStr`; gérer les collisions sans supprimer un fichier étranger; tester les noms non UTF-8, longs et les collisions.

## Acceptation

Les chemins valides ne sont pas rejetés à cause de leur nom et le nettoyage ne touche qu’aux fichiers créés par l’opération. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
