# P111 — Réparer le parcours de fuzzing du lecteur

**État initial :** à préparer.

## Objectif

Les commandes documentées peuvent ne pas lancer cargo-fuzz depuis le dépôt, et le fuzz du reader ne couvre pas la résolution temporelle.

## Plan de travail

Vérifier la syntaxe cargo-fuzz supportée; corriger la procédure; faire passer `resolve_time` dans la cible appropriée et ajouter le cas de régression ciblé.

## Acceptation

Les commandes documentées fonctionnent depuis l’emplacement indiqué et le fuzzer atteint le chemin temporel visé. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
