# P101 — Lecture de fichiers sans limite de taille

**État initial :** à préparer.

## Objectif

La lecture entière a lieu avant la vérification de taille; les fichiers spéciaux ou qui grossissent peuvent bloquer ou épuiser la mémoire.

## Plan de travail

Définir une limite cohérente pour `open` et `update`; borner la lecture même si le fichier change; vérifier le traitement des fichiers non réguliers.

## Acceptation

Les fichiers trop grands et spéciaux échouent de façon bornée et structurée; les cas ordinaires restent compatibles. La décision (corriger, reporter ou classer sans action) est validée par l’utilisateur avant de retirer l’étape de `roadmap.md`.
