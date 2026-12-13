# P110 — Rendre les fixtures oracle réellement vérifiables

**État initial :** à préparer.

## Objectif

Le contrôle actuel semble vérifier la présence des fixtures plutôt que leur contenu, et le smoke test peut répéter des tests unitaires.

## Plan de travail

Vérifier les usages de chaque fixture; soit comparer des résultats attendus réellement, soit supprimer les fixtures inutilisées; préserver les fichiers requis par P51.

## Acceptation

Chaque fixture conservée participe à une assertion utile, ou sa suppression est justifiée; les tests différentiels restent verts. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
