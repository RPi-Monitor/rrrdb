# P108 — Documenter la sérialisation des updates

**État initial :** à préparer.

## Objectif

Des updates concurrents sur un même fichier peuvent perdre une écriture; la règle mono-writer est insuffisamment visible dans l’API.

## Plan de travail

Confirmer la garantie déjà documentée; ajouter un avertissement au rustdoc de `update`; ne considérer un verrou que si le périmètre produit le demande.

## Acceptation

Un appelant de l’API apprend qu’il doit sérialiser les writers par fichier; le comportement est cohérent avec `docs/update-integrity.md`. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
