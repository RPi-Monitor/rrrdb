# P120 — Décider du fsync du répertoire parent

**État initial :** à préparer.

## Objectif

L’absence de fsync du répertoire après rename est déjà documentée comme limite de durabilité; elle n’entraîne pas de fichier partiel.

## Plan de travail

Confirmer le niveau de durabilité attendu et son coût; décider de garder la limite documentée ou de l’étendre; ne pas prétendre qu’un test portable prouve la survie à une coupure électrique.

## Acceptation

La décision sur la garantie après coupure est explicite et la documentation correspond exactement au comportement. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
