# P103 — Préserver les métadonnées lors du renommage atomique

**État initial :** à préparer.

## Objectif

Le remplacement par rename peut changer les permissions et casser la sémantique attendue des liens symboliques ou physiques.

## Plan de travail

Vérifier les exigences du crate pour permissions, symlinks, hardlinks, propriétaire et attributs; choisir ce qui doit être préservé; tester le comportement choisi.

## Acceptation

Les métadonnées garanties et les limites sont explicites; aucun élargissement de permissions ou changement de cible n’est silencieux. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
