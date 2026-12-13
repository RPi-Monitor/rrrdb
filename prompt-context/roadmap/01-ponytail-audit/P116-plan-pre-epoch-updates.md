# P116 — Traiter les horodatages pré-epoch

**État initial :** à préparer.

## Objectif

L’alignement modulo des temps négatifs peut donner des intervalles plus grands que le temps écoulé.

## Plan de travail

Déterminer les temps négatifs atteignables par fichiers étrangers; décider explicitement rejet structuré ou calcul euclidien; distinguer ce cas du contrôle `last_up` de P100.

## Acceptation

Les temps négatifs ne gonflent plus les intervalles et les cas limites sont couverts sans dupliquer le correctif P100. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
