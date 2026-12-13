# P107 — Limiter mémoire et E/S des mises à jour

**État initial :** à préparer.

## Objectif

Le coût actuel dépend de la taille complète du fichier et le plan de mise à jour peut créer beaucoup d’entrées temporaires.

## Plan de travail

Mesurer des profils représentatifs; identifier les allocations et écritures dominantes; proposer le changement minimal et conserver l’atomicité documentée; évaluer aussi l’allocation de `encode_ulong` et la logique NaN dupliquée.

## Acceptation

Les mesures avant/après sont reproductibles; toute optimisation garde les résultats différentiels et les garanties d’intégrité. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
