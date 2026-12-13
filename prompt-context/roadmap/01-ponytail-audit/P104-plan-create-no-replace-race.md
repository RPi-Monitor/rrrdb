# P104 — Éviter la course de `create(overwrite=false)`

**État initial :** à préparer.

## Objectif

La vérification du chemin et le rename final ne garantissent pas qu’un fichier créé concurremment ne sera pas remplacé.

## Plan de travail

Examiner une publication atomique sans remplacement; éviter de construire une image coûteuse si le chemin existe déjà; ajouter un test de concurrence reproductible.

## Acceptation

Deux créations concurrentes ne remplacent pas silencieusement le premier fichier lorsque le remplacement est désactivé. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
