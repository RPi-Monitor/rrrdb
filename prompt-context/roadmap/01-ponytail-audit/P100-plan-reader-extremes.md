# P100 — Extrêmes de `pdp_step` et `last_up`

**État initial :** à préparer.

## Objectif

Le lecteur semble accepter des valeurs qui provoquent une conversion incorrecte ou un panic lors d’un update.

## Plan de travail

Reproduire avec un fichier oracle et un fichier modifié; décider entre rejet structuré et calcul vérifié; couvrir `pdp_step > i64::MAX` et `last_up` négatif par des tests de régression.

## Acceptation

Les entrées sont rejetées proprement ou traitées avec arithmétique vérifiée, sans panic ni écriture incorrecte. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
