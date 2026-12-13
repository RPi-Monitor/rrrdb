# P102 — Sémantique DERIVE divergente

**État initial :** à préparer.

## Objectif

L’audit rapporte des divergences de signe, de valeurs non finies et de troncature de `last_ds` par rapport à RRDtool.

## Plan de travail

Reproduire les cas contre l’oracle; figer la sémantique avant de modifier le parser; couvrir les valeurs négatives, signes mixtes, grandes valeurs et valeurs non finies.

## Acceptation

Les cas retenus correspondent à l’oracle ou toute différence acceptée est documentée; les tests protègent la chaîne DERIVE. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
