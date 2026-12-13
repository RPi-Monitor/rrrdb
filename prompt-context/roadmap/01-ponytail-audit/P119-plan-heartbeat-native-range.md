# P119 — Valider la plage native de `heartbeat`

**État initial :** à préparer.

## Objectif

Sur les cibles 32 bits, un heartbeat trop grand pourrait passer la validation et échouer plus tard pendant l’écriture.

## Plan de travail

Aligner la validation sur les conversions natives déjà appliquées aux autres champs; ajouter un test 32 bits et vérifier l’erreur structurée.

## Acceptation

La valeur hors plage est rejetée avant toute écriture avec l’erreur de validation prévue. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
