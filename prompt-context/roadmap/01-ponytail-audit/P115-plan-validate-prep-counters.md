# P115 — Valider les compteurs de préparation

**État initial :** à préparer.

## Objectif

Des compteurs forgés dans les zones PDP/CDP peuvent produire un dénominateur nul, l’infini ou la perte de données connues.

## Plan de travail

Vérifier les bornes sur des fichiers RRDtool légitimes; choisir entre validation à la lecture et garde de calcul; couvrir un compteur non nul et les limites.

## Acceptation

Aucune entrée mal formée ne produit un résultat infini ou une perte silencieuse; les fichiers valides de l’oracle restent lisibles. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
