# P101b — Écart de couverture `time_seq` hérité de P100

**État initial :** en cours (préalable à P102).

## Objectif

La couverture combinée de production est à 1743/1753 lignes : les 10 lignes manquantes sont les branches défensives de `resolve_update_time` ajoutées par P100 (`fits_time_t(last_up)`, `checked_sub` des bornes de pas), inatteignables ou non testées selon les branches.

## Plan de travail

Option 1 (politique ADR-026) : tester la branche `pre` atteignable (64 bits) et le garde `fits_time_t(last_up)` (32 bits) ; remplacer les `checked_sub` des bornes par la soustraction simple avec preuve d'invariant, les débordements y étant impossibles (`step_i > 0`, reste tronqué du signe de l'opérande).

## Acceptation

Couverture combinée de production à 100 % lignes/branches et mutation effective à 100 % sur le rapport complet ; comportements ordinaires inchangés. La décision est validée par l'utilisateur avant de retirer l'étape de `roadmap.md`.
