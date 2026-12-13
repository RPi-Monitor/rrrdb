# P106 — Retirer ou sécuriser le writer `write_skeleton`

**État initial :** à préparer.

## Objectif

Le writer historique accepte des paramètres invalides et peut produire des fichiers illisibles; il n’est utilisé que par quelques tests.

## Plan de travail

Confirmer tous ses usages; privilégier la suppression et la migration vers `create` si aucun besoin public réel n’existe; sinon faire passer l’écriture par le chemin validé et atomique.

## Acceptation

Aucun chemin public ne produit de fichier invalide sans erreur; les tests associés utilisent l’API retenue. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
