# P121 — Exécuter les branches 32 bits en CI

**État initial :** à préparer.

## Objectif

Des tests conditionnels 32 bits ne sont pas exécutés sur les hôtes 64 bits; leur campagne est liée au futur job CI.

## Plan de travail

Vérifier les tests concernés et le script i686 existant; centraliser le câblage avec P81 et éviter un second job concurrent; conserver les preuves de mutation déjà acquises.

## Acceptation

La CI exécute les tests/campagnes 32 bits prévus par le périmètre et le chevauchement avec P81 est résolu. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
