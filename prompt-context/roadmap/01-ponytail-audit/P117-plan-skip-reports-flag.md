# P117 — Rendre le mode rapide réellement rapide

**État initial :** à préparer.

## Objectif

`--skip-docker` semble encore lancer la génération des rapports, incluant la campagne longue de mutants.

## Plan de travail

Vérifier le contrat voulu pour les options du script; séparer clairement tests rapides et rapports coûteux; supprimer seulement la logique redondante confirmée.

## Acceptation

Le mode rapide omet les rapports coûteux et le mode complet continue de les générer. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
