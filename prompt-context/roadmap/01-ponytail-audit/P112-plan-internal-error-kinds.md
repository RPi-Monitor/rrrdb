# P112 — Classer correctement les erreurs internes

**État initial :** à préparer.

## Objectif

Des erreurs d’encodage ou d’invariant internes semblent être remontées comme erreurs de spécification fournies par l’appelant.

## Plan de travail

Recenser les conversions concernées, notamment `poke_ulong` et `poke_time_t`; distinguer `InternalInvariant` et `Io` selon la cause; tester les variantes publiques. Trier aussi l’intérêt de `#![forbid(unsafe_code)]`.

## Acceptation

Les erreurs internes ne sont plus attribuées à tort aux entrées appelant; les tests vérifient les variantes attendues. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
