# P109 — Ajouter une CI reproductible

**État initial :** à préparer.

## Objectif

Aucun workflow CI n’exécute les contrôles du crate et l’environnement Docker ne fixe pas toutes les versions.

## Plan de travail

Définir les jobs nécessaires à partir des scripts existants; épingler toolchain et image; couvrir les contrôles disponibles sans assouplir les seuils; coordonner l’implémentation avec P81.

## Acceptation

Les contrôles requis s’exécutent en CI sur un environnement reproductible; les observations secondaires `rust-version`, scripts mutants dupliqués et chemin HTML fantôme sont triées. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
